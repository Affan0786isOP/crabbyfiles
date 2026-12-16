//! PCI configuration-space decoding (pure functions).
//!
//! No config-space *access* lives here (that needs port I/O or ECAM
//! MMIO and belongs in the hardware shell, not yet written). What
//! lives here is the decoding logic every PCI driver needs, so it is
//! unit-tested against synthetic config dwords now and reused
//! unchanged when enumeration lands. See `../../docs/DRIVERS.md` for
//! where enumeration fits in the driver model.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciId {
    pub vendor: u16,
    pub device: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub revision: u8,
}

impl PciId {
    /// Decode from config dwords 0x00 (vendor|device) and 0x08
    /// (revision|prog_if|subclass|class).
    pub fn from_config_dwords(d0: u32, d8: u32) -> Option<Self> {
        let vendor = (d0 & 0xFFFF) as u16;
        if vendor == 0xFFFF {
            return None; // no device present
        }
        Some(PciId {
            vendor,
            device: (d0 >> 16) as u16,
            revision: (d8 & 0xFF) as u8,
            prog_if: ((d8 >> 8) & 0xFF) as u8,
            subclass: ((d8 >> 16) & 0xFF) as u8,
            class: ((d8 >> 24) & 0xFF) as u8,
        })
    }

    /// Human-readable class name for boot logs. Only the classes the
    /// prototype's driver roadmap touches are named; the rest get a
    /// generic label rather than a pretend-complete table.
    pub fn class_name(&self) -> &'static str {
        match (self.class, self.subclass) {
            (0x01, 0x06) => "SATA/AHCI storage",
            (0x01, 0x08) => "NVMe storage",
            (0x01, _) => "mass storage",
            (0x02, 0x00) => "ethernet",
            (0x02, _) => "network",
            (0x03, _) => "display",
            (0x0C, 0x03) => "USB host controller",
            (0x06, _) => "bridge",
            _ => "other",
        }
    }

    pub fn is_nvme(&self) -> bool {
        self.class == 0x01 && self.subclass == 0x08
    }
    pub fn is_xhci(&self) -> bool {
        self.class == 0x0C && self.subclass == 0x03 && self.prog_if == 0x30
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarKind {
    Memory32,
    Memory64,
    Io,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub kind: BarKind,
    /// Base address (for Memory64, combined with the next BAR dword
    /// by the caller via `Bar::combine64`).
    pub base: u64,
    pub prefetchable: bool,
}

/// Decode a raw BAR dword. Returns `None` for an unimplemented BAR
/// (reads as 0).
pub fn decode_bar(raw: u32) -> Option<Bar> {
    if raw == 0 {
        return None;
    }
    if raw & 0x1 != 0 {
        return Some(Bar {
            kind: BarKind::Io,
            base: (raw & 0xFFFF_FFFC) as u64,
            prefetchable: false,
        });
    }
    let kind = match (raw >> 1) & 0x3 {
        0 => BarKind::Memory32,
        2 => BarKind::Memory64,
        _ => return None, // reserved encoding
    };
    Some(Bar {
        kind,
        base: (raw & 0xFFFF_FFF0) as u64,
        prefetchable: raw & 0x8 != 0,
    })
}

impl Bar {
    pub fn combine64(&self, high_dword: u32) -> u64 {
        debug_assert_eq!(self.kind, BarKind::Memory64);
        self.base | ((high_dword as u64) << 32)
    }
}

/// BAR size from the standard probe: write all-ones, read back the
/// mask, size = ~(mask & address_bits) + 1. Pure so the arithmetic
/// (a classic off-by-one source) is tested without hardware.
pub fn bar_size_from_probe_mask(kind: BarKind, readback: u32) -> u64 {
    let addr_mask = match kind {
        BarKind::Io => readback & 0xFFFF_FFFC,
        _ => readback & 0xFFFF_FFF0,
    };
    if addr_mask == 0 {
        return 0;
    }
    (!addr_mask as u64) + 1
}

/// Driver match rule: exact vendor/device, or class-based.
/// `0xFFFF`/`0xFF` fields are wildcards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchRule {
    pub vendor: u16,
    pub device: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
}

impl MatchRule {
    pub const fn exact(vendor: u16, device: u16) -> Self {
        MatchRule {
            vendor,
            device,
            class: 0xFF,
            subclass: 0xFF,
            prog_if: 0xFF,
        }
    }
    pub const fn class(class: u8, subclass: u8, prog_if: u8) -> Self {
        MatchRule {
            vendor: 0xFFFF,
            device: 0xFFFF,
            class,
            subclass,
            prog_if,
        }
    }

    /// Match score: higher wins when several drivers claim a device.
    /// Exact ID > class+subclass+prog_if > class+subclass > class.
    /// `None` = no match.
    pub fn score(&self, id: &PciId) -> Option<u32> {
        let mut score = 0u32;
        if self.vendor != 0xFFFF {
            if self.vendor != id.vendor {
                return None;
            }
            score += 100;
            if self.device != 0xFFFF {
                if self.device != id.device {
                    return None;
                }
                score += 100;
            }
        }
        if self.class != 0xFF {
            if self.class != id.class {
                return None;
            }
            score += 10;
            if self.subclass != 0xFF {
                if self.subclass != id.subclass {
                    return None;
                }
                score += 10;
                if self.prog_if != 0xFF {
                    if self.prog_if != id.prog_if {
                        return None;
                    }
                    score += 10;
                }
            }
        }
        Some(score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_id_and_absent_device() {
        // Intel e1000-ish: vendor 0x8086 device 0x100E, class 02/00.
        let id = PciId::from_config_dwords(0x100E_8086, 0x0200_0000).unwrap();
        assert_eq!((id.vendor, id.device), (0x8086, 0x100E));
        assert_eq!(id.class_name(), "ethernet");
        assert!(PciId::from_config_dwords(0xFFFF_FFFF, 0).is_none());
    }

    #[test]
    fn nvme_and_xhci_detection() {
        let nvme = PciId::from_config_dwords(0xA804_144D, 0x0108_0200).unwrap();
        assert!(nvme.is_nvme());
        let xhci = PciId::from_config_dwords(0x1E31_8086, 0x0C03_3000).unwrap();
        assert!(xhci.is_xhci());
    }

    #[test]
    fn bar_decoding() {
        assert_eq!(decode_bar(0), None);
        let mem64 = decode_bar(0xFEB0_000C).unwrap(); // 64-bit, prefetchable
        assert_eq!(mem64.kind, BarKind::Memory64);
        assert!(mem64.prefetchable);
        assert_eq!(mem64.combine64(0x0000_0001), 0x1_FEB0_0000);
        let io = decode_bar(0x0000_C001).unwrap();
        assert_eq!(io.kind, BarKind::Io);
        assert_eq!(io.base, 0xC000);
        // Reserved memory type encoding (01) is rejected.
        assert_eq!(decode_bar(0xFEB0_0002), None);
    }

    #[test]
    fn bar_size_probe_arithmetic() {
        // 16 KiB MMIO BAR: readback mask has low 14 bits clear.
        assert_eq!(
            bar_size_from_probe_mask(BarKind::Memory64, 0xFFFF_C00C),
            0x4000
        );
        // 256-byte IO BAR.
        assert_eq!(bar_size_from_probe_mask(BarKind::Io, 0xFFFF_FF01), 0x100);
        assert_eq!(bar_size_from_probe_mask(BarKind::Memory32, 0), 0);
    }

    #[test]
    fn match_scoring_prefers_exact() {
        let id = PciId::from_config_dwords(0x100E_8086, 0x0200_0000).unwrap();
        let exact = MatchRule::exact(0x8086, 0x100E).score(&id).unwrap();
        let class = MatchRule::class(0x02, 0x00, 0xFF).score(&id).unwrap();
        assert!(exact > class);
        assert_eq!(MatchRule::exact(0x8086, 0x9999).score(&id), None);
        assert_eq!(MatchRule::class(0x01, 0xFF, 0xFF).score(&id), None);
    }
}
