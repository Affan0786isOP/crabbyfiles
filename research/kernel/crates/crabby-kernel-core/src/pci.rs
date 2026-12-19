//! PCI configuration-space decoding (pure functions).
//!
//! Config-space *access* (port I/O / ECAM MMIO) lives in the
//! hardware shell behind the [`ConfigSpace`] trait; everything
//! else — decoding, enumeration (bridge recursion, multi-function,
//! BAR sizing), capability walking, virtio/NVMe probe decode —
//! lives here and is unit-tested against a synthetic config space.
//! See `../../docs/DRIVERS.md` for the driver model this feeds.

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
        if vendor == 0xFFFF || vendor == 0 {
            return None; // no device present (0 is not a vendor)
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
        // Only a Memory64 BAR has a high dword; combining any
        // other kind would invent address bits.
        if self.kind != BarKind::Memory64 {
            return self.base;
        }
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
    // A real BAR mask is contiguous high ones: size is a power
    // of two. A hostile/broken readback with holes would
    // otherwise invent a non-power-of-two size callers align to.
    let size = (!addr_mask as u64) + 1;
    if !size.is_power_of_two() {
        return 0;
    }
    size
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
        if id.vendor == 0xFFFF || id.vendor == 0 {
            return None; // absent device matches nothing
        }
        // An all-wildcard rule matches nothing, not everything.
        if self.vendor == 0xFFFF
            && self.device == 0xFFFF
            && self.class == 0xFF
            && self.subclass == 0xFF
            && self.prog_if == 0xFF
        {
            return None;
        }
        // Every specific (non-wildcard) field must match, even
        // when a coarser field is wildcard: nesting the checks
        // would let e.g. {vendor:*, device:X} match any device.
        let mut score = 0u32;
        if self.vendor != 0xFFFF {
            if self.vendor != id.vendor {
                return None;
            }
            score += 100;
        }
        if self.device != 0xFFFF {
            if self.device != id.device {
                return None;
            }
            score += 100;
        }
        if self.class != 0xFF {
            if self.class != id.class {
                return None;
            }
            score += 10;
        }
        if self.subclass != 0xFF {
            if self.subclass != id.subclass {
                return None;
            }
            score += 10;
        }
        if self.prog_if != 0xFF {
            if self.prog_if != id.prog_if {
                return None;
            }
            score += 10;
        }
        Some(score)
    }
}

// ---- enumeration (config-space access abstracted) ----
//
// The algorithm lives here, generic over a `ConfigSpace` the
// hardware shell implements (legacy CF8/CFC port I/O and/or ECAM
// MMIO from ACPI MCFG). That split means bridge recursion,
// multi-function handling, BAR sizing, and capability walking are
// host-tested against a synthetic config space, and the shell is
// only the two register accesses that cannot be tested without
// booting. Enumeration is read-mostly: the only writes are the
// standard BAR-size probe (all-ones, read mask, restore original,
// with memory/IO decode temporarily cleared in the command
// register) and they are restored before returning. No BAR is
// assigned or moved: firmware pre-assigns on every platform we
// target today, and resource assignment for unconfigured devices
// is a separate, harder rung (see docs/DRIVERS.md).

/// PCI address (segment:bus:device.function). Segment is 0 on
/// single-root-complex machines (all of QEMU q35); MCFG can describe
/// more on real servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciAddress {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

impl PciAddress {
    pub const fn new(segment: u16, bus: u8, device: u8, function: u8) -> Self {
        PciAddress {
            segment,
            bus,
            device,
            function,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.device < 32 && self.function < 8
    }

    /// Value for the legacy CONFIG_ADDRESS port (0xCF8): enable bit,
    /// bus/device/function, dword-aligned register offset. Legacy
    /// access cannot reach offsets >= 256 or segments != 0, which
    /// is exactly what ECAM exists for.
    pub const fn cf8_value(&self, offset: u16) -> u32 {
        0x8000_0000
            | ((self.bus as u32) << 16)
            | (((self.device as u32) & 0x1F) << 11)
            | (((self.function as u32) & 0x7) << 8)
            | ((offset as u32) & 0xFC)
    }

    /// Byte offset into an ECAM window (1 MiB per bus: 32 devices x
    /// 8 functions x 4 KiB config space).
    pub const fn ecam_offset(&self, offset: u16) -> u64 {
        ((self.bus as u64) << 20)
            | (((self.device as u64) & 0x1F) << 15)
            | (((self.function as u64) & 0x7) << 12)
            | ((offset as u64) & 0xFFC)
    }
}

/// Config-space access, implemented by the hardware shell.
/// `offset` is a byte offset, dword-aligned by the caller.
pub trait ConfigSpace {
    fn read32(&mut self, addr: PciAddress, offset: u16) -> u32;
    fn write32(&mut self, addr: PciAddress, offset: u16, value: u32);
}

pub mod command {
    pub const IO_SPACE: u16 = 1 << 0;
    pub const MEMORY_SPACE: u16 = 1 << 1;
    pub const BUS_MASTER: u16 = 1 << 2;
    pub const INTERRUPT_DISABLE: u16 = 1 << 10;

    /// Command/status dword to write to enable memory decode for
    /// probing: MEMORY_SPACE set, BUS_MASTER cleared (a probe must
    /// never leave DMA enabled on a device it is about to touch),
    /// other command bits preserved, status half ZERO — status
    /// bits are write-1-to-clear, so writing back the read status
    /// would clear pending error bits the kernel never saw.
    pub fn enable_memory_decode_value(cmd_status: u32) -> u32 {
        let command = (cmd_status & 0xFFFF) as u16;
        ((command | MEMORY_SPACE) & !BUS_MASTER) as u32
    }
}

/// Validated MMIO window inside a BAR: `Some(base + offset)` only
/// for a sized memory BAR (kind, live slot, power-of-two size,
/// size-aligned base, no wrap) fully containing
/// `[offset, offset+len)`. An unsized BAR (size 0 = sizing
/// skipped/failed) is not a window a probe may dereference.
pub fn bar_window(
    bar: &BarInfo,
    bar_count: u8,
    index: usize,
    offset: u64,
    len: u64,
) -> Option<u64> {
    if bar.kind == BarKind::Io
        || index >= (bar_count as usize).min(6)
        || bar.base == 0
        || bar.size < 16
        || !bar.size.is_power_of_two()
        || bar.base % bar.size != 0
        || bar.base.checked_add(bar.size).is_none()
        || offset.checked_add(len).is_none_or(|end| end > bar.size)
    {
        return None;
    }
    bar.base.checked_add(offset)
}

pub mod cap_id {
    pub const POWER_MANAGEMENT: u8 = 0x01;
    pub const MSI: u8 = 0x05;
    pub const VENDOR_SPECIFIC: u8 = 0x09;
    pub const PCIE: u8 = 0x10;
    pub const MSI_X: u8 = 0x11;
}

/// One decoded + (optionally) sized BAR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarInfo {
    pub kind: BarKind,
    pub base: u64,
    /// Size from the all-ones probe; 0 when sizing was skipped or
    /// the BAR is unimplemented.
    pub size: u64,
    pub prefetchable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciDevice {
    pub address: PciAddress,
    pub id: PciId,
    /// Header layout (bits 0..7 of 0x0E; bit 7 = multi-function,
    /// already consumed by enumeration).
    pub header_type: u8,
    pub command: u16,
    pub status: u16,
    pub bars: [Option<BarInfo>; 6],
    /// BAR slots valid for this header type (6 type-0, 2 bridge).
    pub bar_count: u8,
    pub subsystem_vendor: u16,
    pub subsystem_device: u16,
    pub interrupt_line: u8,
    pub interrupt_pin: u8,
    /// First capability offset, 0 = no capability list.
    pub cap_ptr: u8,
    /// For bridges (header type 1): secondary bus number, else 0.
    pub secondary_bus: u8,
}

impl PciDevice {
    pub const EMPTY: Self = PciDevice {
        address: PciAddress::new(0, 0, 0, 0),
        id: PciId {
            vendor: 0xFFFF,
            device: 0,
            class: 0,
            subclass: 0,
            prog_if: 0,
            revision: 0,
        },
        header_type: 0,
        command: 0,
        status: 0,
        bars: [None; 6],
        bar_count: 0,
        subsystem_vendor: 0,
        subsystem_device: 0,
        interrupt_line: 0,
        interrupt_pin: 0,
        cap_ptr: 0,
        secondary_bus: 0,
    };

    /// First memory BAR with a non-zero base, as (index, info).
    /// NVMe/virtio-modern register blocks live behind one of these.
    pub fn first_memory_bar(&self) -> Option<(usize, BarInfo)> {
        // Only bar_count slots are live for this header type, and
        // a hand-built BarInfo must look like decode_bar/probe
        // output: aligned base, power-of-two size, no wrap.
        let live = (self.bar_count as usize).min(self.bars.len());
        self.bars[..live]
            .iter()
            .enumerate()
            .find_map(|(i, b)| match b {
                Some(info)
                    if info.kind != BarKind::Io
                        && info.base != 0
                        && info.base % 16 == 0
                        && !(info.kind == BarKind::Memory64 && i + 1 >= live)
                        && info.size >= 16
                        && info.size.is_power_of_two()
                        && info.base % info.size == 0
                        && info.base.checked_add(info.size).is_some() =>
                {
                    Some((i, *info))
                }
                _ => None,
            })
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EnumStats {
    pub devices: usize,
    /// Devices found beyond `out` capacity (counted, not stored).
    pub truncated: usize,
    pub bridges: usize,
    pub buses_scanned: usize,
}

fn probe_bars<C: ConfigSpace>(
    cfg: &mut C,
    addr: PciAddress,
    header_type: u8,
    command: u16,
    size_bars: bool,
) -> ([Option<BarInfo>; 6], u8) {
    let bar_count: u8 = match header_type & 0x7F {
        0 => 6,
        1 => 2,
        _ => 1,
    };
    let mut bars = [None; 6];
    // BAR sizing writes all-ones into BARs; decode must be off or
    // the device would briefly claim the top of the address space.
    let decode_was_on =
        command & (command::IO_SPACE | command::MEMORY_SPACE | command::BUS_MASTER) != 0;
    if size_bars && decode_was_on {
        // Bus-master too: all-ones BARs on a DMA-enabled device
        // must not be a window it can act through.
        let cleared =
            (command & !(command::IO_SPACE | command::MEMORY_SPACE | command::BUS_MASTER)) as u32;
        // Status half is write-1-to-clear: writing the read-back
        // status would clear pending error bits. Write zeros.
        cfg.write32(addr, 0x04, cleared);
    }
    let mut i = 0usize;
    while i < bar_count as usize {
        let offset = 0x10 + (i as u16) * 4;
        let raw = cfg.read32(addr, offset);
        if let Some(bar) = decode_bar(raw) {
            if bar.kind == BarKind::Memory64 && i + 1 >= bar_count as usize {
                // 64-bit BAR in the last slot has no high dword;
                // sizing it as 32-bit would invent a base/size.
                i += 1;
                continue;
            }
            let (mut base, mut size) = (bar.base, 0u64);
            if bar.kind == BarKind::Memory64 && i + 1 < bar_count as usize {
                let high_raw = cfg.read32(addr, offset + 4);
                base = bar.combine64(high_raw);
                if size_bars {
                    cfg.write32(addr, offset, 0xFFFF_FFFF);
                    cfg.write32(addr, offset + 4, 0xFFFF_FFFF);
                    let mask_lo = cfg.read32(addr, offset);
                    let mask_hi = cfg.read32(addr, offset + 4);
                    cfg.write32(addr, offset, raw);
                    cfg.write32(addr, offset + 4, high_raw);
                    let lo_size = bar_size_from_probe_mask(bar.kind, mask_lo);
                    // A 64-bit BAR whose size fits in 32 bits reads
                    // back all-ones in the high mask; larger BARs
                    // encode the size across both dwords.
                    size = if mask_hi == 0xFFFF_FFFF {
                        lo_size
                    } else {
                        let mask = ((mask_hi as u64) << 32) | ((mask_lo & 0xFFFF_FFF0) as u64);
                        let size = (!mask).wrapping_add(1);
                        if mask == 0 || !size.is_power_of_two() {
                            0
                        } else {
                            size
                        }
                    };
                }
                bars[i] = Some(BarInfo {
                    kind: bar.kind,
                    base,
                    size,
                    prefetchable: bar.prefetchable,
                });
                i += 2; // high dword consumed
                continue;
            }
            if size_bars {
                cfg.write32(addr, offset, 0xFFFF_FFFF);
                let mask = cfg.read32(addr, offset);
                cfg.write32(addr, offset, raw);
                size = bar_size_from_probe_mask(bar.kind, mask);
            }
            bars[i] = Some(BarInfo {
                kind: bar.kind,
                base,
                size,
                prefetchable: bar.prefetchable,
            });
        }
        i += 1;
    }
    if size_bars && decode_was_on {
        cfg.write32(addr, 0x04, command as u32);
    }
    (bars, bar_count)
}

#[allow(clippy::too_many_arguments)]
fn scan_bus<C: ConfigSpace>(
    cfg: &mut C,
    segment: u16,
    bus: u8,
    size_bars: bool,
    out: &mut [PciDevice],
    stats: &mut EnumStats,
    visited: &mut [u64; 4],
    depth: usize,
) {
    // A bridge pointing at an already-scanned bus (firmware bug or
    // loop) must not recurse forever; depth is belt-and-braces.
    let bit = 1u64 << (bus % 64);
    if visited[(bus / 64) as usize] & bit != 0 || depth > 16 {
        return;
    }
    visited[(bus / 64) as usize] |= bit;
    stats.buses_scanned += 1;

    for device in 0..32u8 {
        let addr0 = PciAddress::new(segment, bus, device, 0);
        if PciId::from_config_dwords(cfg.read32(addr0, 0x00), 0).is_none() {
            continue;
        }
        let header_dword = cfg.read32(addr0, 0x0C);
        let multi_function = (header_dword >> 16) & 0x80 != 0;
        let functions = if multi_function { 8 } else { 1 };
        for function in 0..functions {
            let addr = PciAddress::new(segment, bus, device, function);
            let d0 = cfg.read32(addr, 0x00);
            let Some(id) = PciId::from_config_dwords(d0, cfg.read32(addr, 0x08)) else {
                continue;
            };
            let cmd_status = cfg.read32(addr, 0x04);
            let command = (cmd_status & 0xFFFF) as u16;
            let status = (cmd_status >> 16) as u16;
            let header_type = ((cfg.read32(addr, 0x0C) >> 16) & 0x7F) as u8;
            let (bars, bar_count) = probe_bars(cfg, addr, header_type, command, size_bars);
            let interrupt = cfg.read32(addr, 0x3C);
            let (sub_vendor, sub_device) = if header_type == 0 {
                let s = cfg.read32(addr, 0x2C);
                ((s & 0xFFFF) as u16, (s >> 16) as u16)
            } else {
                (0, 0)
            };
            let cap_ptr = if status & (1 << 4) != 0 {
                (cfg.read32(addr, 0x34) & 0xFC) as u8
            } else {
                0
            };
            let secondary_bus = if header_type == 1 {
                ((cfg.read32(addr, 0x18) >> 8) & 0xFF) as u8
            } else {
                0
            };
            let dev = PciDevice {
                address: addr,
                id,
                header_type,
                command,
                status,
                bars,
                bar_count,
                subsystem_vendor: sub_vendor,
                subsystem_device: sub_device,
                interrupt_line: (interrupt & 0xFF) as u8,
                interrupt_pin: ((interrupt >> 8) & 0xFF) as u8,
                cap_ptr,
                secondary_bus,
            };
            if stats.devices < out.len() {
                out[stats.devices] = dev;
                stats.devices += 1;
            } else {
                stats.truncated += 1;
            }
            if header_type == 1 {
                stats.bridges += 1;
                if secondary_bus != 0 && secondary_bus != bus {
                    scan_bus(
                        cfg,
                        segment,
                        secondary_bus,
                        size_bars,
                        out,
                        stats,
                        visited,
                        depth + 1,
                    );
                }
            }
        }
    }
}

/// Enumerate one segment starting at `start_bus`, recursing through
/// PCI-PCI bridges. Fixed-capacity output; overflow is counted in
/// `truncated`, never silently dropped. `size_bars` runs the
/// all-ones BAR probe (writes, all restored).
pub fn enumerate<C: ConfigSpace>(
    cfg: &mut C,
    segment: u16,
    start_bus: u8,
    size_bars: bool,
    out: &mut [PciDevice],
) -> EnumStats {
    let mut stats = EnumStats::default();
    let mut visited = [0u64; 4];
    scan_bus(
        cfg,
        segment,
        start_bus,
        size_bars,
        out,
        &mut stats,
        &mut visited,
        0,
    );
    stats
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    pub id: u8,
    pub offset: u8,
}

/// Walk the standard capability list. Bounded and cycle-safe:
/// firmware/device bugs producing a loop terminate the walk
/// instead of hanging boot.
pub fn walk_capabilities<C: ConfigSpace>(
    cfg: &mut C,
    addr: PciAddress,
    cap_ptr: u8,
    out: &mut [Capability],
) -> usize {
    if !addr.is_valid() || cap_ptr % 4 != 0 {
        return 0; // aliased address / unaligned pointer: no walk
    }
    let mut count = 0usize;
    let mut seen = [0u64; 4]; // offsets are 4-aligned: 64 slots
    let mut offset = cap_ptr;
    while offset >= 0x40 {
        let slot = (offset / 4) as usize;
        if seen[slot / 64] & (1u64 << (slot % 64)) != 0 {
            break; // cycle
        }
        seen[slot / 64] |= 1u64 << (slot % 64);
        let header = cfg.read32(addr, offset as u16);
        let id = (header & 0xFF) as u8;
        if id == 0xFF || id == 0 {
            break; // absent / reserved id: not a capability
        }
        if count < out.len() {
            out[count] = Capability { id, offset };
            count += 1;
        } else {
            break;
        }
        let next = ((header >> 8) & 0xFF) as u8;
        if next % 4 != 0 {
            break; // unaligned next pointer: broken list
        }
        offset = next;
    }
    count
}

// ---- virtio PCI transport (probe-level decode) ----

pub const VIRTIO_VENDOR: u16 = 0x1AF4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtioKind {
    Network,
    Block,
    Console,
    Rng,
    Balloon,
    Scsi,
    NineP,
    Gpu,
    Input,
    Vsock,
    Fs,
    /// Modern device id (0x1040 + type) we do not name yet.
    Modern(u16),
    /// Transitional/legacy id we do not name yet.
    Legacy(u16),
}

impl VirtioKind {
    pub fn name(&self) -> &'static str {
        match self {
            VirtioKind::Network => "virtio-net",
            VirtioKind::Block => "virtio-blk",
            VirtioKind::Console => "virtio-console",
            VirtioKind::Rng => "virtio-rng",
            VirtioKind::Balloon => "virtio-balloon",
            VirtioKind::Scsi => "virtio-scsi",
            VirtioKind::NineP => "virtio-9p",
            VirtioKind::Gpu => "virtio-gpu",
            VirtioKind::Input => "virtio-input",
            VirtioKind::Vsock => "virtio-vsock",
            VirtioKind::Fs => "virtio-fs",
            VirtioKind::Modern(_) => "virtio-modern-unknown",
            VirtioKind::Legacy(_) => "virtio-legacy-unknown",
        }
    }
}

/// Classify a virtio PCI device. Modern (virtio 1.x) ids are
/// 0x1040 + virtio device type; transitional devices keep legacy
/// ids (0x1000 net, 0x1001 blk, ...) and may expose both the
/// legacy IO BAR and the modern capability structures.
pub fn virtio_kind(id: &PciId) -> Option<VirtioKind> {
    if id.vendor != VIRTIO_VENDOR {
        return None;
    }
    Some(match id.device {
        0x1000 => VirtioKind::Network,
        0x1001 => VirtioKind::Block,
        0x1002 => VirtioKind::Balloon,
        0x1003 => VirtioKind::Console,
        0x1004 => VirtioKind::Scsi,
        0x1005 => VirtioKind::Rng,
        0x1009 => VirtioKind::NineP,
        d if d >= 0x1040 => match d - 0x1040 {
            1 => VirtioKind::Network,
            2 => VirtioKind::Block,
            3 => VirtioKind::Console,
            4 => VirtioKind::Rng,
            5 => VirtioKind::Balloon,
            8 => VirtioKind::Scsi,
            9 => VirtioKind::NineP,
            16 => VirtioKind::Gpu,
            18 => VirtioKind::Input,
            19 => VirtioKind::Vsock,
            26 => VirtioKind::Fs,
            t => VirtioKind::Modern(t),
        },
        d => VirtioKind::Legacy(d),
    })
}

pub mod virtio_cfg {
    pub const COMMON: u8 = 1;
    pub const NOTIFY: u8 = 2;
    pub const ISR: u8 = 3;
    pub const DEVICE: u8 = 4;
    pub const PCI: u8 = 5;
}

/// A decoded virtio vendor-specific capability: where a config
/// structure lives (BAR + offset + length). This is the modern
/// transport's discovery mechanism; no fixed BAR layout is assumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtioCap {
    pub cfg_type: u8,
    pub bar: u8,
    pub offset: u32,
    pub length: u32,
    /// Only for NOTIFY caps (cap_len >= 20).
    pub notify_off_multiplier: u32,
}

/// Decode from the capability's config dwords:
/// [vndr|next|len|type, bar|pad, offset, length, multiplier?].
/// Returns `None` if it is not a virtio vendor cap or is truncated.
pub fn decode_virtio_cap(dwords: &[u32]) -> Option<VirtioCap> {
    if dwords.len() < 4 {
        return None;
    }
    let d0 = dwords[0];
    if (d0 & 0xFF) as u8 != cap_id::VENDOR_SPECIFIC {
        return None;
    }
    let cap_len = ((d0 >> 16) & 0xFF) as usize;
    if cap_len < 16 || cap_len > dwords.len() * 4 {
        return None; // truncated relative to its own claim
    }
    let cfg_type = (d0 >> 24) as u8;
    let bar = (dwords[1] & 0xFF) as u8;
    if bar > 5
        || dwords[3] == 0
        || cap_len % 4 != 0
        || !(virtio_cfg::COMMON..=virtio_cfg::PCI).contains(&cfg_type)
        || dwords[1] >> 8 != 0
    {
        return None;
    }
    // offset+length must not wrap the BAR window.
    dwords[2].checked_add(dwords[3])?;
    if cfg_type == virtio_cfg::NOTIFY && cap_len < 20 {
        return None; // multiplier dword is mandatory for notify
    }
    Some(VirtioCap {
        cfg_type,
        bar,
        offset: dwords[2],
        length: dwords[3],
        notify_off_multiplier: if cap_len >= 20 && dwords.len() >= 5 {
            dwords[4]
        } else {
            0
        },
    })
}

/// Snapshot of the virtio common-config fields a probe reads.
/// Offsets (virtio 1.x §4.1.4.3): device_feature_select 0x00,
/// device_feature 0x04, msix_config 0x10, num_queues 0x12,
/// device_status 0x14, config_generation 0x15.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtioProbe {
    pub kind: VirtioKind,
    pub features_lo: u32,
    pub features_hi: u32,
    pub num_queues: u16,
    pub device_status: u8,
    pub config_generation: u8,
}

impl VirtioProbe {
    /// VIRTIO_F_VERSION_1 is feature bit 32.
    pub fn version1(&self) -> bool {
        self.features_hi & 1 != 0
    }
}

// ---- NVMe controller register decode (probe-level) ----

pub mod nvme_reg {
    pub const CAP: u64 = 0x00; // u64
    pub const VS: u64 = 0x08; // u32
    pub const CC: u64 = 0x14; // u32
    pub const CSTS: u64 = 0x1C; // u32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NvmeCap {
    /// Maximum queue entries supported (0-based in hardware).
    pub mqes: u16,
    pub contiguous_queues_required: bool,
    /// Arbitration mechanism supported bitmask.
    pub ams: u8,
    /// Timeout (500 ms units) for CSTS.RDY transitions.
    pub timeout_500ms: u8,
    /// Doorbell stride exponent: stride = 4 << dstrd bytes.
    pub dstrd: u8,
    /// Command sets supported bitmask (bit 0 = NVM).
    pub css: u8,
    pub mps_min: u8,
    pub mps_max: u8,
}

pub fn parse_nvme_cap(cap: u64) -> NvmeCap {
    NvmeCap {
        mqes: (cap & 0xFFFF) as u16,
        contiguous_queues_required: cap & (1 << 16) != 0,
        ams: ((cap >> 17) & 0x3) as u8,
        timeout_500ms: ((cap >> 24) & 0xFF) as u8,
        dstrd: ((cap >> 32) & 0xF) as u8,
        css: ((cap >> 37) & 0xFF) as u8,
        mps_min: ((cap >> 48) & 0xF) as u8,
        mps_max: ((cap >> 52) & 0xF) as u8,
    }
}

impl NvmeCap {
    pub fn doorbell_stride(&self) -> u64 {
        // Mask to the hardware field width: pub fields can be
        // hand-built with values that would overflow the shift.
        4u64 << (self.dstrd & 0xF)
    }
    /// Minimum memory page size the controller accepts.
    pub fn min_page_size(&self) -> u64 {
        4096u64 << (self.mps_min & 0xF)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NvmeVersion {
    pub major: u16,
    pub minor: u8,
    pub tertiary: u8,
}

pub fn parse_nvme_vs(vs: u32) -> NvmeVersion {
    NvmeVersion {
        major: (vs >> 16) as u16,
        minor: ((vs >> 8) & 0xFF) as u8,
        tertiary: (vs & 0xFF) as u8,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NvmeStatus {
    pub ready: bool,
    pub fatal: bool,
    pub shutdown_status: u8,
}

pub fn parse_nvme_csts(csts: u32) -> NvmeStatus {
    NvmeStatus {
        ready: csts & 1 != 0,
        fatal: csts & (1 << 1) != 0,
        shutdown_status: ((csts >> 2) & 0x3) as u8,
    }
}

#[cfg(test)]
mod enum_tests {
    use super::*;

    /// Synthetic config space: 2 buses x 32 x 8 x 256 bytes,
    /// dword-addressed, absent = all-ones.
    type FakeFunc = (u8, u8, u8, [u32; 64]);

    struct FakeCfg {
        // (bus, device, function) -> 64 dwords
        funcs: [Option<FakeFunc>; 8],
        writes: usize,
    }

    impl FakeCfg {
        fn new() -> Self {
            FakeCfg {
                funcs: [None; 8],
                writes: 0,
            }
        }
        fn add(&mut self, bus: u8, dev: u8, func: u8, dwords: &[(u16, u32)]) {
            let slot = self.funcs.iter_mut().find(|s| s.is_none()).unwrap();
            let mut arr = [0u32; 64];
            for &(off, v) in dwords {
                arr[(off / 4) as usize] = v;
            }
            *slot = Some((bus, dev, func, arr));
        }
        fn find(&mut self, addr: PciAddress) -> Option<&mut [u32; 64]> {
            self.funcs.iter_mut().flatten().find_map(|(b, d, f, arr)| {
                if *b == addr.bus && *d == addr.device && *f == addr.function {
                    Some(arr)
                } else {
                    None
                }
            })
        }
    }

    impl ConfigSpace for FakeCfg {
        fn read32(&mut self, addr: PciAddress, offset: u16) -> u32 {
            match self.find(addr) {
                Some(arr) => arr[(offset / 4) as usize & 0x3F],
                None => 0xFFFF_FFFF,
            }
        }
        fn write32(&mut self, addr: PciAddress, offset: u16, value: u32) {
            self.writes += 1;
            if let Some(arr) = self.find(addr) {
                // Emulate BAR size-mask behaviour for the NVMe BAR:
                // writing all-ones to BAR0 reads back a 16 KiB mask.
                if addr.bus == 1 && addr.device == 0 && offset == 0x10 && value == 0xFFFF_FFFF {
                    arr[4] = 0xFFFF_C00C;
                    return;
                }
                if addr.bus == 1 && addr.device == 0 && offset == 0x14 && value == 0xFFFF_FFFF {
                    arr[5] = 0xFFFF_FFFF;
                    return;
                }
                arr[(offset / 4) as usize & 0x3F] = value;
            }
        }
    }

    fn fake_topology() -> FakeCfg {
        let mut cfg = FakeCfg::new();
        // Host bridge 00:00.0 (class 06/00), no BARs.
        cfg.add(
            0,
            0,
            0,
            &[
                (0x00, 0x29C0_8086),
                (0x08, 0x0600_0002),
                (0x0C, 0x0000_0000),
            ],
        );
        // PCI-PCI bridge 00:01.0 -> secondary bus 1, multi-function
        // header bit set on a second device below instead.
        cfg.add(
            0,
            1,
            0,
            &[
                (0x00, 0x244E_8086),
                (0x08, 0x0604_0000),
                (0x0C, 0x0001_0000), // header type 1
                (0x18, 0x0002_0100), // primary 0, secondary 1, subordinate 2
            ],
        );
        // NVMe on bus 1: 01:00.0, 64-bit BAR0 16 KiB, cap list at
        // 0x40 (MSI-X -> vendor), command = MEM|BUS_MASTER.
        cfg.add(
            1,
            0,
            0,
            &[
                (0x00, 0x5845_1B36), // QEMU NVMe-ish vendor/device
                (0x04, 0x0010_0006), // status cap-list | command
                (0x08, 0x0108_0200),
                (0x0C, 0x0000_0000),
                (0x10, 0xFEB0_000C),
                (0x14, 0x0000_0000),
                (0x2C, 0x0001_1B36),
                (0x34, 0x40),
                (0x3C, 0x0000_010B), // pin 1, line 11
                (0x40, 0x0000_5011), // MSI-X, next 0x50
                (0x50, 0x0000_0009), // vendor, next 0
            ],
        );
        // Virtio-net transitional 00:03.0 multi-function, func 1 is
        // virtio-blk modern.
        cfg.add(
            0,
            3,
            0,
            &[
                (0x00, 0x1000_1AF4),
                (0x08, 0x0200_0000),
                (0x0C, 0x0080_0000), // multi-function, type 0
                (0x10, 0x0000_C001), // legacy IO BAR
            ],
        );
        cfg.add(
            0,
            3,
            1,
            &[
                (0x00, 0x1042_1AF4),
                (0x08, 0x0100_0000),
                (0x0C, 0x0000_0000),
            ],
        );
        cfg
    }

    #[test]
    fn cf8_and_ecam_encodings() {
        let a = PciAddress::new(0, 1, 0x1F, 7);
        assert_eq!(
            a.cf8_value(0x10),
            0x8000_0000 | (1 << 16) | (0x1F << 11) | (7 << 8) | 0x10
        );
        assert_eq!(
            a.ecam_offset(0x40),
            (1 << 20) | (0x1F << 15) | (7 << 12) | 0x40
        );
    }

    #[test]
    fn enumerates_bridges_multifunction_and_sizes_bars() {
        let mut cfg = fake_topology();
        let mut out = [PciDevice::EMPTY; 16];
        let stats = enumerate(&mut cfg, 0, 0, true, &mut out);
        assert_eq!(stats.devices, 5);
        assert_eq!(stats.bridges, 1);
        assert_eq!(stats.buses_scanned, 2);
        let nvme = out[..5].iter().find(|d| d.id.is_nvme()).unwrap();
        assert_eq!(nvme.address, PciAddress::new(0, 1, 0, 0));
        let (idx, bar) = nvme.first_memory_bar().unwrap();
        assert_eq!(idx, 0);
        assert_eq!(bar.base, 0xFEB0_0000);
        assert_eq!(bar.size, 0x4000);
        assert_eq!(nvme.interrupt_pin, 1);
        assert_eq!(nvme.cap_ptr, 0x40);
        // BAR restored after sizing, command decode restored.
        assert_eq!(cfg.read32(nvme.address, 0x10), 0xFEB0_000C);
        assert_eq!(cfg.read32(nvme.address, 0x04) & 0xFFFF, 0x0006);
        // Both functions of the multi-function device found.
        assert!(out[..5].iter().any(|d| d.address.function == 1));
    }

    #[test]
    fn enumeration_truncation_is_counted() {
        let mut cfg = fake_topology();
        let mut out = [PciDevice::EMPTY; 2];
        let stats = enumerate(&mut cfg, 0, 0, false, &mut out);
        assert_eq!(stats.devices, 2);
        assert_eq!(stats.truncated, 3);
    }

    #[test]
    fn capability_walk_and_cycle_safety() {
        let mut cfg = fake_topology();
        let addr = PciAddress::new(0, 1, 0, 0);
        let mut caps = [Capability { id: 0, offset: 0 }; 8];
        let n = walk_capabilities(&mut cfg, addr, 0x40, &mut caps);
        assert_eq!(n, 2);
        assert_eq!(caps[0].id, cap_id::MSI_X);
        assert_eq!(caps[1].id, cap_id::VENDOR_SPECIFIC);
        // Make a cycle: vendor cap points back to 0x40.
        cfg.write32(addr, 0x50, 0x0000_4009);
        let n = walk_capabilities(&mut cfg, addr, 0x40, &mut caps);
        assert_eq!(n, 2); // terminates
    }

    #[test]
    fn virtio_classification_and_cap_decode() {
        let net = PciId::from_config_dwords(0x1000_1AF4, 0x0200_0000).unwrap();
        assert_eq!(virtio_kind(&net), Some(VirtioKind::Network));
        let blk = PciId::from_config_dwords(0x1042_1AF4, 0).unwrap();
        assert_eq!(virtio_kind(&blk), Some(VirtioKind::Block));
        let intel = PciId::from_config_dwords(0x100E_8086, 0).unwrap();
        assert_eq!(virtio_kind(&intel), None);

        // Common cfg cap: len 16, type 1, BAR 4, offset 0, len 0x1000.
        let cap = decode_virtio_cap(&[0x0110_0009, 0x0000_0004, 0, 0x1000]).unwrap();
        assert_eq!(cap.cfg_type, virtio_cfg::COMMON);
        assert_eq!(cap.bar, 4);
        assert_eq!(cap.length, 0x1000);
        // Notify cap with multiplier.
        let cap = decode_virtio_cap(&[0x0214_0009, 4, 0x3000, 0x1000, 4]).unwrap();
        assert_eq!(cap.notify_off_multiplier, 4);
        // Not a vendor cap / truncated.
        assert_eq!(decode_virtio_cap(&[0x0110_0011, 4, 0, 0x1000]), None);
        assert_eq!(decode_virtio_cap(&[0x0110_0009, 4]), None);
    }

    #[test]
    fn nvme_register_decode() {
        // QEMU-like CAP: MQES 2047, CQR, TO 0x1E, DSTRD 0, CSS NVM.
        let cap_raw = 2047u64 | (1 << 16) | (0x1Eu64 << 24) | (1u64 << 37);
        let cap = parse_nvme_cap(cap_raw);
        assert_eq!(cap.mqes, 2047);
        assert!(cap.contiguous_queues_required);
        assert_eq!(cap.doorbell_stride(), 4);
        assert_eq!(cap.min_page_size(), 4096);
        let vs = parse_nvme_vs(0x0001_0400); // NVMe 1.4.0
        assert_eq!((vs.major, vs.minor), (1, 4));
        let st = parse_nvme_csts(0b001);
        assert!(st.ready && !st.fatal);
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

#[cfg(test)]
mod hostile_tests {
    use super::*;
    #[test]
    fn match_rule_specific_fields_not_ignored_under_wildcards() {
        let id = PciId::from_config_dwords(0x100E_8086, 0x0200_0000).unwrap();
        // Vendor wildcard but device specific: must not match others.
        let r = MatchRule {
            vendor: 0xFFFF,
            device: 0x9999,
            class: 0xFF,
            subclass: 0xFF,
            prog_if: 0xFF,
        };
        assert_eq!(r.score(&id), None);
        // Class wildcard but subclass specific.
        let r = MatchRule {
            vendor: 0xFFFF,
            device: 0xFFFF,
            class: 0xFF,
            subclass: 0x06,
            prog_if: 0xFF,
        };
        assert_eq!(r.score(&id), None);
        let r = MatchRule {
            vendor: 0xFFFF,
            device: 0xFFFF,
            class: 0x02,
            subclass: 0xFF,
            prog_if: 0x30,
        };
        assert_eq!(r.score(&id), None);
    }
    #[test]
    fn virtio_cap_hostile_fields_rejected() {
        // bar 9, length wrapping offset
        assert_eq!(decode_virtio_cap(&[0x0110_0009, 9, 0, 0x1000]), None);
        assert_eq!(
            decode_virtio_cap(&[0x0110_0009, 4, 0xFFFF_F000, 0x2000]),
            None
        );
        assert_eq!(decode_virtio_cap(&[0x0110_0009, 4, 0, 0]), None);
        // cap_len claims 0x40 bytes but only 16 supplied
        assert_eq!(decode_virtio_cap(&[0x0140_0009, 4, 0, 0x1000]), None);
        // notify cap without multiplier dword
        assert_eq!(decode_virtio_cap(&[0x0210_0009, 4, 0, 0x1000]), None);
    }
    #[test]
    fn nvme_shift_fields_masked_in_methods() {
        let cap = NvmeCap {
            mqes: 0,
            contiguous_queues_required: false,
            ams: 0,
            timeout_500ms: 0,
            dstrd: 255,
            css: 0,
            mps_min: 255,
            mps_max: 0,
        };
        assert_eq!(cap.doorbell_stride(), 4u64 << 15);
        assert_eq!(cap.min_page_size(), 4096u64 << 15);
    }
    struct Cfg;
    impl ConfigSpace for Cfg {
        fn read32(&mut self, a: PciAddress, offset: u16) -> u32 {
            if a.device != 0 {
                return 0xFFFF_FFFF;
            }
            match offset {
                0x00 => 0x0001_8086,
                0x08 => 0x0604_0000,
                0x0C => 0x0001_0000, // bridge, header type 1 (2 BARs)
                0x10 => 0,           // BAR0 unimplemented
                0x14 => 0xFEB0_000C, // BAR1 claims 64-bit: no BAR2 exists
                0x18 => 0,           // secondary bus 0
                _ => 0,
            }
        }
        fn write32(&mut self, _a: PciAddress, _o: u16, _v: u32) {}
    }
    #[test]
    fn bridge_last_bar_64bit_not_sized_as_32() {
        let mut cfg = Cfg;
        let mut out = [PciDevice::EMPTY; 4];
        let stats = enumerate(&mut cfg, 0, 0, true, &mut out);
        assert_eq!(stats.devices, 1);
        assert_eq!(out[0].bars[1], None);
    }
    struct CapCfg;
    impl ConfigSpace for CapCfg {
        fn read32(&mut self, _a: PciAddress, _o: u16) -> u32 {
            0
        }
        fn write32(&mut self, _a: PciAddress, _o: u16, _v: u32) {}
    }
    #[test]
    fn capability_id_zero_terminates() {
        let mut cfg = CapCfg;
        let mut caps = [Capability { id: 0, offset: 0 }; 4];
        assert_eq!(
            walk_capabilities(&mut cfg, PciAddress::new(0, 0, 0, 0), 0x40, &mut caps),
            0
        );
        // Aliased address (device 32 masks to 0) walks nothing.
        assert_eq!(
            walk_capabilities(&mut cfg, PciAddress::new(0, 0, 32, 0), 0x40, &mut caps),
            0
        );
    }
    #[test]
    fn wildcard_rule_and_forged_bars_match_nothing() {
        let id = PciId::from_config_dwords(0x100E_8086, 0x0200_0000).unwrap();
        assert_eq!(MatchRule::class(0xFF, 0xFF, 0xFF).score(&id), None);
        let absent = PciId {
            vendor: 0xFFFF,
            ..id
        };
        assert_eq!(MatchRule::exact(0xFFFF, 0x100E).score(&absent), None);
        // Non-contiguous BAR mask invents no size.
        assert_eq!(bar_size_from_probe_mask(BarKind::Memory32, 0xFFF0_F00C), 0);
        // combine64 on a 32-bit BAR invents no high bits.
        let bar = decode_bar(0xFEB0_0000).unwrap();
        assert_eq!(bar.combine64(0xFFFF_FFFF), 0xFEB0_0000);
        // Forged device: BAR past bar_count / misaligned base.
        let mut dev = PciDevice::EMPTY;
        dev.bar_count = 1;
        dev.bars[1] = Some(BarInfo {
            kind: BarKind::Memory64,
            base: 0xFEB0_0000,
            size: 0x4000,
            prefetchable: false,
        });
        assert_eq!(dev.first_memory_bar(), None);
        dev.bar_count = 6;
        dev.bars[0] = Some(BarInfo {
            kind: BarKind::Memory32,
            base: 0xFEB0_0001,
            size: 0x4000,
            prefetchable: false,
        });
        assert_eq!(dev.first_memory_bar().unwrap().0, 1);
    }
}

#[cfg(test)]
mod hostile_round3_tests {
    use super::*;
    #[test]
    fn vendor_zero_is_absent_and_w1c_status_never_written_back() {
        assert_eq!(PciId::from_config_dwords(0x0001_0000, 0), None);
        // ensure-memory-decode value: MEMORY set, BUS_MASTER cleared,
        // status half zero (W1C bits must not be written back).
        let v = command::enable_memory_decode_value(0xFFFF_0006);
        assert_eq!(v, command::MEMORY_SPACE as u32);
        let v = command::enable_memory_decode_value(0x8000_0401);
        assert_eq!(v & 0xFFFF_0000, 0);
        assert_eq!(v as u16 & command::MEMORY_SPACE, command::MEMORY_SPACE);
        assert_eq!(v as u16 & command::BUS_MASTER, 0);
        assert_eq!(v as u16 & command::IO_SPACE, command::IO_SPACE);
    }
    #[test]
    fn bar_window_requires_sized_memory_bar() {
        let io = BarInfo {
            kind: BarKind::Io,
            base: 0xC000,
            size: 0x100,
            prefetchable: false,
        };
        assert_eq!(bar_window(&io, 6, 0, 0, 0x16), None);
        let unsized_bar = BarInfo {
            kind: BarKind::Memory64,
            base: 0xFEB0_0000,
            size: 0,
            prefetchable: false,
        };
        assert_eq!(bar_window(&unsized_bar, 6, 0, 0, 0x16), None);
        let wrap = BarInfo {
            kind: BarKind::Memory64,
            base: u64::MAX - 0xFFF,
            size: 0x1000,
            prefetchable: false,
        };
        assert_eq!(bar_window(&wrap, 6, 0, 0, 0x16), None);
        let ok = BarInfo {
            kind: BarKind::Memory64,
            base: 0xFEB0_0000,
            size: 0x4000,
            prefetchable: false,
        };
        assert_eq!(bar_window(&ok, 6, 0, 0x100, 0x16), Some(0xFEB0_0100));
        assert_eq!(bar_window(&ok, 6, 0, 0x3FF0, 0x16), None);
        assert_eq!(bar_window(&ok, 1, 4, 0, 0x16), None);
        // first_memory_bar must not hand out an unsized BAR either.
        let mut dev = PciDevice::EMPTY;
        dev.bar_count = 6;
        dev.bars[0] = Some(unsized_bar);
        assert_eq!(dev.first_memory_bar(), None);
    }
    struct RecCfg {
        writes: [(u16, u32); 8],
        n: usize,
    }
    impl ConfigSpace for RecCfg {
        fn read32(&mut self, a: PciAddress, offset: u16) -> u32 {
            if a.device != 0 {
                return 0xFFFF_FFFF;
            }
            match offset {
                0x00 => 0x0001_8086,
                0x04 => 0x0010_0006, // status cap bit | MEM|BUS_MASTER
                0x08 => 0x0108_0200,
                0x10 => 0xFEB0_000C,
                _ => 0,
            }
        }
        fn write32(&mut self, _a: PciAddress, offset: u16, value: u32) {
            if self.n < self.writes.len() {
                self.writes[self.n] = (offset, value);
                self.n += 1;
            }
        }
    }
    #[test]
    fn bar_sizing_clears_bus_master_and_status() {
        let mut cfg = RecCfg {
            writes: [(0, 0); 8],
            n: 0,
        };
        let mut out = [PciDevice::EMPTY; 4];
        let stats = enumerate(&mut cfg, 0, 0, true, &mut out);
        assert_eq!(stats.devices, 1);
        // First write is the command clear: decode AND bus-master
        // off, status half zero. Last restores the original command.
        assert_eq!(cfg.writes[0], (0x04, 0));
        assert_eq!(cfg.writes[cfg.n - 1], (0x04, 0x0006));
    }
}
