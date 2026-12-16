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
        Some(u64::from_le_bytes(bytes[24..32].try_into().unwrap()))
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
    let off = 36 + i * 8;
    bytes
        .get(off..off + 8)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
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
