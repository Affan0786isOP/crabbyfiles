//! ACPI table header parsing (RSDP, XSDT) from byte slices.
//!
//! Parsing only, from slices the caller provides: the boot crate will
//! eventually hand us the RSDP physical address from the UEFI config
//! table, and turning physical addresses into slices is the hardware
//! shell's job (identity-mapped firmware paging makes it a cast
//! today; our own paging will need a phys-to-virt story tomorrow).
//! Checksums are always verified: ACPI tables in the wild are
//! occasionally corrupt, and trusting one blindly is how kernels
//! chase ghosts.
//!
//! Explicitly NOT here: the AML interpreter. DSDT/SSDT bytecode
//! interpretation is required for real power management, PCI IRQ
//! routing, and embedded controllers, and writing one is a project
//! in itself (see docs/DRIVERS.md); this prototype does not pretend
//! otherwise.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rsdp {
    /// ACPI revision (0 = 1.0, 2+ = 2.0+).
    pub revision: u8,
    /// 32-bit RSDT address (always present).
    pub rsdt_addr: u32,
    /// 64-bit XSDT address (ACPI 2.0+ only).
    pub xsdt_addr: Option<u64>,
    pub oem_id: [u8; 6],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpiError {
    TooShort,
    BadSignature,
    BadChecksum,
    BadLength,
}

fn checksum_ok(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b)) == 0
}

/// Parse an RSDP from the start of `bytes` (at least 20 bytes for
/// ACPI 1.0, 36 for 2.0+).
pub fn parse_rsdp(bytes: &[u8]) -> Result<Rsdp, AcpiError> {
    if bytes.len() < 20 {
        return Err(AcpiError::TooShort);
    }
    if &bytes[0..8] != b"RSD PTR " {
        return Err(AcpiError::BadSignature);
    }
    if !checksum_ok(&bytes[0..20]) {
        return Err(AcpiError::BadChecksum);
    }
    let revision = bytes[15];
    let rsdt_addr = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    if rsdt_addr == 0 {
        // The shell dereferences this address; 0 is not a table.
        return Err(AcpiError::BadLength);
    }
    let mut oem_id = [0u8; 6];
    oem_id.copy_from_slice(&bytes[9..15]);
    let xsdt_addr = if revision >= 2 {
        if bytes.len() < 36 {
            return Err(AcpiError::TooShort);
        }
        let length = u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize;
        if length < 36 || length > bytes.len() {
            return Err(AcpiError::BadLength);
        }
        if !checksum_ok(&bytes[0..length]) {
            return Err(AcpiError::BadChecksum);
        }
        let xsdt = u64::from_le_bytes(bytes[24..32].try_into().unwrap());
        if xsdt == 0 {
            return Err(AcpiError::BadLength);
        }
        Some(xsdt)
    } else {
        None
    };
    Ok(Rsdp {
        revision,
        rsdt_addr,
        xsdt_addr,
        oem_id,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdtHeader {
    pub signature: [u8; 4],
    pub length: u32,
    pub revision: u8,
    pub oem_id: [u8; 6],
}

/// Parse and checksum-verify a System Description Table header.
/// `bytes` must cover the whole table (`length` bytes).
pub fn parse_sdt(bytes: &[u8]) -> Result<SdtHeader, AcpiError> {
    if bytes.len() < 36 {
        return Err(AcpiError::TooShort);
    }
    let length = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if (length as usize) < 36 || (length as usize) > bytes.len() {
        return Err(AcpiError::BadLength);
    }
    if !checksum_ok(&bytes[..length as usize]) {
        return Err(AcpiError::BadChecksum);
    }
    let mut signature = [0u8; 4];
    signature.copy_from_slice(&bytes[0..4]);
    let mut oem_id = [0u8; 6];
    oem_id.copy_from_slice(&bytes[10..16]);
    Ok(SdtHeader {
        signature,
        length,
        revision: bytes[8],
        oem_id,
    })
}

/// Entry count of an XSDT (8-byte pointers after the 36-byte header).
pub fn xsdt_entry_count(header: &SdtHeader) -> usize {
    (header.length as usize).saturating_sub(36) / 8
}

/// Read the `i`-th XSDT entry address from the full table bytes.
pub fn xsdt_entry(bytes: &[u8], i: usize) -> Option<u64> {
    // The entry must lie inside the table's own declared length,
    // not merely inside whatever slice the caller handed us
    // (bytes past the table are some other table's data).
    if bytes.len() < 36 || &bytes[0..4] != b"XSDT" {
        return None;
    }
    let table_len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    if table_len < 36 || table_len > bytes.len() {
        return None;
    }
    // Checked: a hostile/huge index must yield None, not overflow.
    let off = i.checked_mul(8)?.checked_add(36)?;
    let end = off.checked_add(8)?;
    if end > table_len {
        return None;
    }
    bytes
        .get(off..end)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
}

// ---- MCFG: PCI Express ECAM windows ----

/// One ECAM window from the ACPI MCFG table: config space for
/// `segment`, buses `start_bus..=end_bus`, memory-mapped at `base`
/// (1 MiB per bus; see `pci::PciAddress::ecam_offset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McfgEntry {
    pub base: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

impl McfgEntry {
    pub fn contains(&self, segment: u16, bus: u8) -> bool {
        self.segment == segment && bus >= self.start_bus && bus <= self.end_bus
    }
    /// ECAM window size in bytes.
    pub fn window_bytes(&self) -> u64 {
        // Inverted range (only constructible by hand; parse_mcfg
        // skips those) is an empty window, not an underflow.
        if self.end_bus < self.start_bus {
            return 0;
        }
        ((self.end_bus as u64 - self.start_bus as u64) + 1) << 20
    }
}

/// Parse an MCFG table into `out`; returns the entry count stored
/// (extra entries beyond capacity are counted in the second tuple
/// element as truncated, never silently dropped). The 8 reserved
/// bytes after the 36-byte SDT header precede 16-byte entries:
/// base u64, segment u16, start bus u8, end bus u8, reserved u32.
pub fn parse_mcfg(bytes: &[u8], out: &mut [McfgEntry]) -> Result<(usize, usize), AcpiError> {
    let header = parse_sdt(bytes)?;
    if &header.signature != b"MCFG" {
        return Err(AcpiError::BadSignature);
    }
    let len = header.length as usize;
    if len < 44 {
        return Err(AcpiError::BadLength);
    }
    let entries = (len - 44) / 16;
    let mut stored = 0usize;
    let mut valid = 0usize;
    for i in 0..entries {
        let off = 44 + i * 16;
        let entry = McfgEntry {
            base: u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap()),
            segment: u16::from_le_bytes(bytes[off + 8..off + 10].try_into().unwrap()),
            start_bus: bytes[off + 10],
            end_bus: bytes[off + 11],
        };
        if entry.end_bus < entry.start_bus
            || entry.base == 0
            || !entry.base.is_multiple_of(1 << 20)
            // Window must not wrap the address space.
            || entry.base.checked_add(entry.window_bytes()).is_none()
            // A second window claiming buses an earlier stored
            // window already claims is ambiguous: first wins.
            || out[..stored].iter().any(|prev| {
                (prev.segment == entry.segment
                    && entry.start_bus <= prev.end_bus
                    && prev.start_bus <= entry.end_bus)
                    // Physically overlapping ECAM windows alias one
                    // segment's config space as another's.
                    || (entry.base < prev.base + prev.window_bytes()
                        && prev.base < entry.base + entry.window_bytes())
            })
        {
            continue; // bogus entry: skip, do not trust the window
        }
        valid += 1;
        if stored < out.len() {
            out[stored] = entry;
            stored += 1;
        }
    }
    // Truncated = valid entries that did not fit; bogus entries
    // are skipped, not truncation.
    Ok((stored, valid - stored))
}

// ---- FADT (FACP) and HPET tables ----

/// ACPI Generic Address Structure (12 bytes): where a register
/// block lives, without dereferencing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenericAddress {
    /// 0 = system memory, 1 = system I/O, 2 = PCI config, ...
    pub address_space: u8,
    pub bit_width: u8,
    pub bit_offset: u8,
    pub access_size: u8,
    pub address: u64,
}

fn parse_gas(bytes: &[u8], off: usize) -> GenericAddress {
    GenericAddress {
        address_space: bytes[off],
        bit_width: bytes[off + 1],
        bit_offset: bytes[off + 2],
        access_size: bytes[off + 3],
        address: u64::from_le_bytes(bytes[off + 4..off + 12].try_into().unwrap()),
    }
}

/// The FADT fields this kernel can act on without an AML
/// interpreter: where the DSDT/FACS live, the SCI interrupt,
/// the fixed PM register blocks, feature flags, and the
/// reset register when firmware advertises one. Parsing is
/// checksum-verified like every table here; a zero DSDT is
/// refused because the shell would dereference it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fadt {
    pub revision: u8,
    /// FACS address (x_firmware_ctrl preferred when present).
    pub firmware_ctrl: u64,
    /// DSDT address (x_dsdt preferred when present).
    pub dsdt: u64,
    pub preferred_pm_profile: u8,
    pub sci_interrupt: u16,
    pub smi_command_port: u32,
    pub acpi_enable: u8,
    pub acpi_disable: u8,
    pub pm1a_event_block: u32,
    pub pm1b_event_block: u32,
    pub pm1a_control_block: u32,
    pub pm1b_control_block: u32,
    pub pm_timer_block: u32,
    pub gpe0_block: u32,
    pub gpe1_block: u32,
    pub pm1_event_len: u8,
    pub pm1_control_len: u8,
    pub pm_timer_len: u8,
    pub flags: u32,
    /// Present only when the table is long enough and the
    /// RESET_REG_SUP flag (bit 10) is set.
    pub reset_register: Option<GenericAddress>,
    pub reset_value: u8,
    /// IAPC boot architecture flags (0 when the table predates
    /// the field).
    pub iapc_boot_arch: u16,
}

impl Fadt {
    /// HW_REDUCED_ACPI flag (bit 20): no fixed PM registers.
    pub fn hw_reduced(&self) -> bool {
        self.flags & (1 << 20) != 0
    }
}

pub fn parse_fadt(bytes: &[u8]) -> Result<Fadt, AcpiError> {
    let header = parse_sdt(bytes)?;
    if &header.signature != b"FACP" {
        return Err(AcpiError::BadSignature);
    }
    let len = header.length as usize;
    // 116 bytes covers the ACPI 1.0 layout through `flags`;
    // anything shorter cannot carry the fixed blocks.
    if len < 116 {
        return Err(AcpiError::BadLength);
    }
    let u32_at = |off: usize| u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
    let u64_at = |off: usize| u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
    // The 64-bit pointers (ACPI 2.0+, offsets 132/140) win
    // when the table carries them and they are non-zero;
    // firmware that leaves them zero keeps the 32-bit pair.
    let firmware_ctrl = if len >= 140 && u64_at(132) != 0 {
        u64_at(132)
    } else {
        u64::from(u32_at(36))
    };
    let dsdt = if len >= 148 && u64_at(140) != 0 {
        u64_at(140)
    } else {
        u64::from(u32_at(40))
    };
    if dsdt == 0 {
        return Err(AcpiError::BadLength);
    }
    let flags = u32_at(112);
    let (reset_register, reset_value) = if len >= 129 && flags & (1 << 10) != 0 {
        let gas = parse_gas(bytes, 116);
        // A reset register firmware claims but addresses at
        // zero, or in an address space no reset can use, is
        // not a reset path; refuse the table rather than
        // record a register a later rung would write to.
        if gas.address == 0 || gas.address_space > 1 || gas.access_size > 4 {
            return Err(AcpiError::BadLength);
        }
        (Some(gas), bytes[128])
    } else {
        (None, 0)
    };
    Ok(Fadt {
        revision: header.revision,
        firmware_ctrl,
        dsdt,
        preferred_pm_profile: bytes[45],
        sci_interrupt: u16::from_le_bytes(bytes[46..48].try_into().unwrap()),
        smi_command_port: u32_at(48),
        acpi_enable: bytes[52],
        acpi_disable: bytes[53],
        pm1a_event_block: u32_at(56),
        pm1b_event_block: u32_at(60),
        pm1a_control_block: u32_at(64),
        pm1b_control_block: u32_at(68),
        pm_timer_block: u32_at(76),
        gpe0_block: u32_at(80),
        gpe1_block: u32_at(84),
        pm1_event_len: bytes[88],
        pm1_control_len: bytes[89],
        pm_timer_len: bytes[91],
        flags,
        reset_register,
        reset_value,
        iapc_boot_arch: u16::from_le_bytes(bytes[109..111].try_into().unwrap()),
    })
}

/// HPET description table: the timer block's MMIO base and
/// identity. This parses and validates the table only;
/// operating the HPET (and calibrating against it) is a
/// later rung and needs boot evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hpet {
    pub event_timer_block_id: u32,
    pub base: GenericAddress,
    pub number: u8,
    pub minimum_tick: u16,
    pub page_protection: u8,
}

pub fn parse_hpet(bytes: &[u8]) -> Result<Hpet, AcpiError> {
    let header = parse_sdt(bytes)?;
    if &header.signature != b"HPET" {
        return Err(AcpiError::BadSignature);
    }
    if (header.length as usize) < 56 {
        return Err(AcpiError::BadLength);
    }
    let base = parse_gas(bytes, 40);
    // The HPET register block is memory-mapped by definition;
    // an I/O-space or zero base is not an HPET we can map.
    if base.address == 0 || base.address_space != 0 {
        return Err(AcpiError::BadLength);
    }
    Ok(Hpet {
        event_timer_block_id: u32::from_le_bytes(bytes[36..40].try_into().unwrap()),
        base,
        number: bytes[52],
        minimum_tick: u16::from_le_bytes(bytes[53..55].try_into().unwrap()),
        page_protection: bytes[55],
    })
}

#[cfg(test)]
mod fadt_hpet_tests {
    use super::*;

    fn fix_checksum(b: &mut [u8]) {
        b[9] = 0;
        let sum: u8 = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[9] = 0u8.wrapping_sub(sum);
    }

    fn make_fadt(len: usize) -> [u8; 276] {
        let mut b = [0u8; 276];
        b[0..4].copy_from_slice(b"FACP");
        b[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        b[8] = 6;
        b[10..16].copy_from_slice(b"CRABBY");
        b[36..40].copy_from_slice(&0x7FFF_0000u32.to_le_bytes()); // FACS
        b[40..44].copy_from_slice(&0x7FFE_0000u32.to_le_bytes()); // DSDT
        b[45] = 1; // desktop profile
        b[46..48].copy_from_slice(&9u16.to_le_bytes()); // SCI
        b[48..52].copy_from_slice(&0xB2u32.to_le_bytes()); // SMI cmd
        b[52] = 0xA0;
        b[53] = 0xA1;
        b[56..60].copy_from_slice(&0x600u32.to_le_bytes());
        b[64..68].copy_from_slice(&0x604u32.to_le_bytes());
        b[76..80].copy_from_slice(&0x608u32.to_le_bytes());
        b[88] = 4;
        b[89] = 2;
        b[91] = 4;
        b[109..111].copy_from_slice(&0x0003u16.to_le_bytes());
        // flags: RESET_REG_SUP
        b[112..116].copy_from_slice(&(1u32 << 10).to_le_bytes());
        if len >= 129 {
            b[116] = 1; // reset reg: system I/O
            b[117] = 8;
            b[119] = 1;
            b[120..128].copy_from_slice(&0xCF9u64.to_le_bytes());
            b[128] = 0x06;
        }
        if len >= 148 {
            b[132..140].copy_from_slice(&0x1_7FFF_0000u64.to_le_bytes());
            b[140..148].copy_from_slice(&0x1_7FFE_0000u64.to_le_bytes());
        }
        fix_checksum(&mut b[..len]);
        b
    }

    #[test]
    fn parses_fadt_prefers_64bit_pointers() {
        let f = parse_fadt(&make_fadt(276)[..276]).unwrap();
        assert_eq!(f.dsdt, 0x1_7FFE_0000);
        assert_eq!(f.firmware_ctrl, 0x1_7FFF_0000);
        assert_eq!(f.sci_interrupt, 9);
        assert_eq!(f.pm1a_control_block, 0x604);
        assert_eq!(f.pm_timer_block, 0x608);
        assert_eq!(f.iapc_boot_arch, 3);
        assert!(!f.hw_reduced());
        let reset = f.reset_register.unwrap();
        assert_eq!((reset.address_space, reset.address), (1, 0xCF9));
        assert_eq!(f.reset_value, 0x06);
        // ACPI 1.0-length table: 32-bit pointers, no reset reg.
        let f = parse_fadt(&make_fadt(116)[..116]).unwrap();
        assert_eq!(f.dsdt, 0x7FFE_0000);
        assert_eq!(f.reset_register, None);
    }

    #[test]
    fn fadt_refuses_zero_dsdt_short_and_bogus_reset() {
        let mut b = make_fadt(276);
        b[40..44].copy_from_slice(&0u32.to_le_bytes());
        b[140..148].copy_from_slice(&0u64.to_le_bytes());
        fix_checksum(&mut b);
        assert_eq!(parse_fadt(&b[..276]), Err(AcpiError::BadLength));
        assert_eq!(
            parse_fadt(&make_fadt(100)[..100]),
            Err(AcpiError::BadLength)
        );
        let mut b = make_fadt(276);
        b[120..128].copy_from_slice(&0u64.to_le_bytes());
        fix_checksum(&mut b);
        assert_eq!(parse_fadt(&b), Err(AcpiError::BadLength));
        let mut b = make_fadt(276);
        b[0] = b'X';
        fix_checksum(&mut b);
        assert_eq!(parse_fadt(&b), Err(AcpiError::BadSignature));
        // Corrupt checksum refuses even with good fields.
        let mut b = make_fadt(276);
        b[45] ^= 1;
        assert_eq!(parse_fadt(&b), Err(AcpiError::BadChecksum));
    }

    #[test]
    fn parses_hpet_and_refuses_non_mmio_base() {
        let mut b = [0u8; 56];
        b[0..4].copy_from_slice(b"HPET");
        b[4..8].copy_from_slice(&56u32.to_le_bytes());
        b[8] = 1;
        b[10..16].copy_from_slice(b"CRABBY");
        b[36..40].copy_from_slice(&0x8086_A201u32.to_le_bytes());
        b[40] = 0; // system memory
        b[41] = 64;
        b[44..52].copy_from_slice(&0xFED0_0000u64.to_le_bytes());
        b[52] = 0;
        b[53..55].copy_from_slice(&0x0080u16.to_le_bytes());
        fix_checksum(&mut b);
        let h = parse_hpet(&b).unwrap();
        assert_eq!(h.base.address, 0xFED0_0000);
        assert_eq!(h.minimum_tick, 0x80);
        let mut bad = b.clone();
        bad[40] = 1; // I/O space is not an HPET base
        fix_checksum(&mut bad);
        assert_eq!(parse_hpet(&bad), Err(AcpiError::BadLength));
        let mut bad = b;
        bad[44..52].copy_from_slice(&0u64.to_le_bytes());
        fix_checksum(&mut bad);
        assert_eq!(parse_hpet(&bad), Err(AcpiError::BadLength));
    }
}

#[cfg(test)]
mod mcfg_tests {
    use super::*;

    fn make_mcfg() -> [u8; 44 + 32] {
        let mut b = [0u8; 44 + 32];
        b[0..4].copy_from_slice(b"MCFG");
        b[4..8].copy_from_slice(&((44 + 32) as u32).to_le_bytes());
        b[8] = 1;
        b[10..16].copy_from_slice(b"CRABBY");
        // Entry 0: segment 0, buses 0..=255 at 0xB000_0000 (q35-like).
        b[44..52].copy_from_slice(&0xB000_0000u64.to_le_bytes());
        b[52..54].copy_from_slice(&0u16.to_le_bytes());
        b[54] = 0;
        b[55] = 255;
        // Entry 1: bogus (end < start), must be skipped.
        b[60..68].copy_from_slice(&0xC000_0000u64.to_le_bytes());
        b[70] = 10;
        b[71] = 5;
        let sum: u8 = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[9] = 0u8.wrapping_sub(sum);
        b
    }

    #[test]
    fn parses_mcfg_and_skips_bogus() {
        let b = make_mcfg();
        let mut out = [McfgEntry {
            base: 0,
            segment: 0,
            start_bus: 0,
            end_bus: 0,
        }; 4];
        let (n, truncated) = parse_mcfg(&b, &mut out).unwrap();
        assert_eq!(n, 1);
        assert_eq!(truncated, 0); // bogus entry skipped, not truncation
        assert_eq!(out[0].base, 0xB000_0000);
        assert!(out[0].contains(0, 200));
        assert!(!out[0].contains(1, 0));
        assert_eq!(out[0].window_bytes(), 256 << 20);
    }

    #[test]
    fn rejects_wrong_signature() {
        let mut b = make_mcfg();
        b[0] = b'X';
        // Fix checksum so signature is the failing check.
        b[9] = 0;
        let sum: u8 = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[9] = 0u8.wrapping_sub(sum);
        let mut out = [McfgEntry {
            base: 0,
            segment: 0,
            start_bus: 0,
            end_bus: 0,
        }; 1];
        assert_eq!(parse_mcfg(&b, &mut out), Err(AcpiError::BadSignature));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_rsdp_v2() -> [u8; 36] {
        let mut b = [0u8; 36];
        b[0..8].copy_from_slice(b"RSD PTR ");
        b[9..15].copy_from_slice(b"CRABBY");
        b[15] = 2;
        b[16..20].copy_from_slice(&0x000F_0000u32.to_le_bytes());
        b[20..24].copy_from_slice(&36u32.to_le_bytes());
        b[24..32].copy_from_slice(&0x0000_0001_0000_0000u64.to_le_bytes());
        // Fix v1 checksum (byte 8) over first 20 bytes.
        let sum: u8 = b[0..20].iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[8] = 0u8.wrapping_sub(sum);
        // Fix extended checksum (byte 32) over all 36.
        let sum: u8 = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[32] = 0u8.wrapping_sub(sum);
        b
    }

    #[test]
    fn parses_rsdp_v2() {
        let b = make_rsdp_v2();
        let r = parse_rsdp(&b).unwrap();
        assert_eq!(r.revision, 2);
        assert_eq!(r.xsdt_addr, Some(0x1_0000_0000));
        assert_eq!(&r.oem_id, b"CRABBY");
    }

    #[test]
    fn rejects_corrupt_rsdp() {
        let mut b = make_rsdp_v2();
        b[16] ^= 0xFF;
        assert_eq!(parse_rsdp(&b), Err(AcpiError::BadChecksum));
        let mut b = make_rsdp_v2();
        b[0] = b'X';
        assert_eq!(parse_rsdp(&b), Err(AcpiError::BadSignature));
        assert_eq!(parse_rsdp(&b[..10]), Err(AcpiError::TooShort));
    }

    #[test]
    fn parses_xsdt_entries() {
        // XSDT with 2 entries: 36 + 16 = 52 bytes.
        let mut b = [0u8; 52];
        b[0..4].copy_from_slice(b"XSDT");
        b[4..8].copy_from_slice(&52u32.to_le_bytes());
        b[8] = 1;
        b[10..16].copy_from_slice(b"CRABBY");
        b[36..44].copy_from_slice(&0x1111_0000u64.to_le_bytes());
        b[44..52].copy_from_slice(&0x2222_0000u64.to_le_bytes());
        let sum: u8 = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[9] = 0u8.wrapping_sub(sum);
        let h = parse_sdt(&b).unwrap();
        assert_eq!(&h.signature, b"XSDT");
        assert_eq!(xsdt_entry_count(&h), 2);
        assert_eq!(xsdt_entry(&b, 1), Some(0x2222_0000));
        assert_eq!(xsdt_entry(&b, 2), None);
    }
}

#[cfg(test)]
mod hostile_tests {
    use super::*;
    #[test]
    fn xsdt_entry_huge_index_does_not_overflow() {
        assert_eq!(xsdt_entry(&[0u8; 64], usize::MAX), None);
        assert_eq!(xsdt_entry(&[0u8; 64], usize::MAX / 8), None);
    }
    #[test]
    fn xsdt_entry_beyond_declared_length_is_none() {
        // Slice is longer than the table: entry 1 lives in the
        // next table's bytes and must not be returned.
        let mut b = [0u8; 64];
        b[0..4].copy_from_slice(b"XSDT");
        b[4..8].copy_from_slice(&44u32.to_le_bytes());
        b[36..44].copy_from_slice(&0x1111_0000u64.to_le_bytes());
        b[44..52].copy_from_slice(&0x2222_0000u64.to_le_bytes());
        assert_eq!(xsdt_entry(&b, 0), Some(0x1111_0000));
        assert_eq!(xsdt_entry(&b, 1), None);
        b[0] = b'F'; // not an XSDT at all
        assert_eq!(xsdt_entry(&b, 0), None);
    }
    #[test]
    fn mcfg_window_bytes_inverted_range_is_zero() {
        let e = McfgEntry {
            base: 0x1000_0000,
            segment: 0,
            start_bus: 10,
            end_bus: 5,
        };
        assert_eq!(e.window_bytes(), 0);
    }
}

#[cfg(test)]
mod hostile_round3_tests {
    use super::*;
    fn fix_rsdp(b: &mut [u8; 36]) {
        b[8] = 0;
        b[32] = 0;
        let s: u8 = b[0..20].iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[8] = 0u8.wrapping_sub(s);
        let s: u8 = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[32] = 0u8.wrapping_sub(s);
    }
    fn rsdp() -> [u8; 36] {
        let mut b = [0u8; 36];
        b[0..8].copy_from_slice(b"RSD PTR ");
        b[9..15].copy_from_slice(b"CRABBY");
        b[15] = 2;
        b[16..20].copy_from_slice(&0xF_0000u32.to_le_bytes());
        b[20..24].copy_from_slice(&36u32.to_le_bytes());
        b[24..32].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        fix_rsdp(&mut b);
        b
    }
    #[test]
    fn rsdp_zero_table_addresses_rejected() {
        // find_table dereferences xsdt_addr/rsdt_addr: a checksummed
        // RSDP naming address 0 must not become a null dereference.
        let mut b = rsdp();
        b[24..32].copy_from_slice(&0u64.to_le_bytes());
        fix_rsdp(&mut b);
        assert!(parse_rsdp(&b).is_err());
        let mut b = rsdp();
        b[15] = 0;
        b[16..20].copy_from_slice(&0u32.to_le_bytes());
        fix_rsdp(&mut b);
        assert!(parse_rsdp(&b).is_err());
    }
    #[test]
    fn mcfg_physically_overlapping_windows_skipped() {
        // Two windows, different segments, same ECAM base: segment 1
        // would alias segment 0 config space. Second must be skipped.
        let mut b = [0u8; 44 + 32];
        b[0..4].copy_from_slice(b"MCFG");
        b[4..8].copy_from_slice(&76u32.to_le_bytes());
        b[8] = 1;
        b[10..16].copy_from_slice(b"CRABBY");
        for (i, seg) in [0u16, 1].iter().enumerate() {
            let off = 44 + i * 16;
            b[off..off + 8].copy_from_slice(&0xB000_0000u64.to_le_bytes());
            b[off + 8..off + 10].copy_from_slice(&seg.to_le_bytes());
            b[off + 10] = 0;
            b[off + 11] = 15;
        }
        let s: u8 = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[9] = 0u8.wrapping_sub(s);
        let mut out = [McfgEntry {
            base: 0,
            segment: 0,
            start_bus: 0,
            end_bus: 0,
        }; 4];
        let (n, truncated) = parse_mcfg(&b, &mut out).unwrap();
        assert_eq!((n, truncated), (1, 0));
    }
}
