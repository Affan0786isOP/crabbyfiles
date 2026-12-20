//! PCI enumeration + virtio/NVMe probe (hardware shell).
//!
//! Config-space access only lives here: legacy CF8/CFC port I/O
//! and ECAM MMIO (window from ACPI MCFG, preferred when present —
//! it reaches extended config space and non-zero segments).
//! Enumeration, BAR sizing, capability walking, and register
//! decoding are host-tested core logic (`crabby_kernel_core::pci`).
//!
//! Probe scope, stated plainly: devices are identified, BARs are
//! sized (probe writes restored), virtio common-config features
//! are read, NVMe CAP/VS/CC/CSTS are read and decoded. Nothing is
//! operated: no virtqueue is set up, DRIVER_OK is never set, the
//! NVMe controller is not enabled, bus-master/DMA is never turned
//! on. Registry binding runs under a probe policy (MMIO + port
//! I/O granted, IRQ/DMA withheld), so DMA drivers correctly show
//! as Denied until IOMMU bring-up — see docs/DRIVERS.md.
//!
//! This runs in stage 1, before our page tables replace the
//! firmware identity map, so BAR/ECAM MMIO uses firmware mappings
//! (uncacheable for device windows). After the CR3 switch our
//! identity map is cached RW; touching device MMIO through it
//! without UC page splits would be wrong, which is one reason
//! probing happens here and operating drivers wait for the
//! MMIO-mapping rung.

use core::fmt::Write as _;

use crabby_kernel_core::acpi::{parse_mcfg, McfgEntry};
use crabby_kernel_core::driver::{
    builtin, BindingState, Bus, Capabilities, DeviceDescriptor, DriverStage, Registry,
};
use crabby_kernel_core::pci::{
    bar_window, cap_id, command, decode_virtio_cap, enumerate_with_scratch, parse_nvme_cap,
    parse_nvme_cc, parse_nvme_csts, parse_nvme_vs, virtio_cfg, virtio_kind, walk_capabilities,
    BarInterval, Capability, ConfigSpace, PciAddress, PciDevice, VirtioKind, VirtioProbe,
};

use super::apic_hw;
use super::Serial;

const CF8: u16 = 0xCF8;
const CFC: u16 = 0xCFC;
pub const MAX_PCI_DEVICES: usize = 64;

unsafe fn outl(port: u16, value: u32) {
    core::arch::asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack));
}
unsafe fn inl(port: u16) -> u32 {
    let value: u32;
    core::arch::asm!("in eax, dx", out("eax") value, in("dx") port, options(nomem, nostack));
    value
}

/// Combined config access: ECAM when an MCFG window covers the
/// address, legacy CF8/CFC otherwise (segment 0, offset < 256).
pub struct HwConfig {
    ecam: [Option<McfgEntry>; 4],
}

impl HwConfig {
    fn ecam_addr(&self, addr: PciAddress, offset: u16) -> Option<u64> {
        self.ecam.iter().flatten().find_map(|e| {
            if e.contains(addr.segment, addr.bus) {
                // ECAM bus numbering is relative to the window.
                let rel = PciAddress::new(
                    addr.segment,
                    addr.bus - e.start_bus,
                    addr.device,
                    addr.function,
                );
                rel.ecam_offset(offset).map(|o| e.base + o)
            } else {
                None
            }
        })
    }
}

impl ConfigSpace for HwConfig {
    fn read32(&mut self, addr: PciAddress, offset: u16) -> u32 {
        if let Some(mmio) = self.ecam_addr(addr, offset) {
            return unsafe { core::ptr::read_volatile(mmio as *const u32) };
        }
        let Some(cf8) = addr.cf8_value(offset) else {
            return 0xFFFF_FFFF;
        };
        unsafe {
            outl(CF8, cf8);
            inl(CFC)
        }
    }

    fn write32(&mut self, addr: PciAddress, offset: u16, value: u32) {
        if let Some(mmio) = self.ecam_addr(addr, offset) {
            unsafe { core::ptr::write_volatile(mmio as *mut u32, value) };
            return;
        }
        let Some(cf8) = addr.cf8_value(offset) else {
            return;
        };
        unsafe {
            outl(CF8, cf8);
            outl(CFC, value);
        }
    }
}

fn discover_mcfg(rsdp_addr: u64) -> ([Option<McfgEntry>; 4], usize) {
    let mut windows = [None; 4];
    let Some((addr, len)) = apic_hw::find_table(rsdp_addr, b"MCFG") else {
        return (windows, 0);
    };
    let bytes = unsafe { core::slice::from_raw_parts(addr as *const u8, len) };
    let mut entries = [McfgEntry {
        base: 0,
        segment: 0,
        start_bus: 0,
        end_bus: 0,
    }; 4];
    match parse_mcfg(bytes, &mut entries) {
        Ok((n, truncated)) => {
            for (slot, entry) in windows.iter_mut().zip(entries.iter().take(n)) {
                *slot = Some(*entry);
            }
            // Truncated windows are reported in the count's
            // high bits via summary: return n + truncated*1000
            // is ugly; instead caller treats >4 as truncated.
            (windows, n + truncated)
        }
        Err(_) => (windows, 0),
    }
}

#[derive(Clone, Copy, Default)]
pub struct PciSummary {
    pub devices: usize,
    pub truncated: usize,
    pub bridges: usize,
    pub buses: usize,
    pub ecam_windows: usize,
    pub bound: usize,
    pub probe_only: usize,
    pub ambiguous: usize,
    pub denied: usize,
    pub unmatched: usize,
    pub design_only: usize,
    pub virtio_probed: usize,
    pub virtio_net: bool,
    pub virtio_blk: bool,
    pub virtio_version1: bool,
    pub nvme_probed: bool,
    pub nvme_major: u16,
    pub nvme_minor: u8,
    pub nvme_mqes: u16,
    pub nvme_ready: bool,
    pub quiesce_failures: usize,
    pub mcfg_truncated: usize,
}

/// Enable memory-space decode (never bus-master) so BAR registers
/// can be read. Firmware usually leaves it on; if we turned it on
/// we leave it on and say so in the log via the returned flag.
fn ensure_memory_decode(cfg: &mut HwConfig, dev: &PciDevice) -> bool {
    // Re-read: enumeration-time command may be stale. Write only
    // if memory decode is off or bus-master is on (probe must not
    // touch a DMA-enabled device). The value zeroes the W1C
    // status half — writing back read status would clear pending
    // error bits.
    let cmd_status = cfg.read32(dev.address, 0x04);
    let cmd = (cmd_status & 0xFFFF) as u16;
    if cmd & command::MEMORY_SPACE != 0 && cmd & command::BUS_MASTER == 0 {
        return false;
    }
    cfg.write32(
        dev.address,
        0x04,
        command::enable_memory_decode_value(cmd_status),
    );
    true
}

fn probe_virtio(cfg: &mut HwConfig, dev: &PciDevice, serial: &mut Serial) -> Option<VirtioProbe> {
    let kind = virtio_kind(&dev.id)?;
    let mut caps = [Capability { id: 0, offset: 0 }; 24];
    let (cap_count, caps_incomplete) = walk_capabilities(cfg, dev.address, dev.cap_ptr, &mut caps);
    if caps_incomplete {
        let _ = writeln!(
            serial,
            "virtio probe: capability list truncated/broken after {} caps",
            cap_count
        );
    }
    let mut common = None;
    let mut notify_multiplier = 0u32;
    let mut notify_seen = false;
    let mut cap_types = [0u8; 8];
    let mut cap_type_count = 0usize;
    for cap in &caps[..cap_count] {
        if cap.id != cap_id::VENDOR_SPECIFIC {
            continue;
        }
        // The 5-dword vendor cap must fit standard config space;
        // reading past 0xFF aliases extended config / absent reads.
        if cap.offset as usize + 20 > 256 {
            continue;
        }
        let mut dwords = [0u32; 5];
        for (i, d) in dwords.iter_mut().enumerate() {
            *d = cfg.read32(dev.address, cap.offset as u16 + (i as u16) * 4);
        }
        if let Some(vcap) = decode_virtio_cap(&dwords) {
            if cap_type_count < cap_types.len() {
                cap_types[cap_type_count] = vcap.cfg_type;
                cap_type_count += 1;
            }
            // Duplicate COMMON/NOTIFY caps are ambiguous: which
            // structure is real is device-chosen. Refuse the probe
            // rather than letting the last cap win.
            if vcap.cfg_type == virtio_cfg::COMMON {
                if common.is_some() {
                    let _ = writeln!(
                        serial,
                        "virtio probe: duplicate common-config cap; refusing"
                    );
                    return None;
                }
                common = Some(vcap);
            }
            if vcap.cfg_type == virtio_cfg::NOTIFY {
                if notify_seen {
                    let _ = writeln!(serial, "virtio probe: duplicate notify cap; refusing");
                    return None;
                }
                notify_seen = true;
                notify_multiplier = vcap.notify_off_multiplier;
            }
        }
    }
    let Some(common) = common else {
        let _ = writeln!(
            serial,
            "virtio probe: {} at {:04x}:{:02x}:{:02x}.{} legacy-only (no common-config cap); not probed further",
            kind.name(),
            dev.address.segment, dev.address.bus, dev.address.device, dev.address.function
        );
        return None;
    };
    let bar = dev.bars.get(common.bar as usize).copied().flatten()?;
    if common.length < 0x16 {
        return None;
    }
    // Sized memory BAR only, window fully inside it, no wrap:
    // an IO/unsized BAR must never be dereferenced as MMIO.
    let Some(base) = bar_window(
        &bar,
        dev.bar_count,
        common.bar as usize,
        common.offset as u64,
        common.length as u64,
    ) else {
        let _ = writeln!(
            serial,
            "virtio probe: common cfg not in a sized memory BAR{}; refusing",
            common.bar
        );
        return None;
    };
    let enabled = ensure_memory_decode(cfg, dev);
    // Common-config layout: feature select/feature (u32 pair),
    // num_queues u16 @0x12, device_status u8 @0x14, generation
    // u8 @0x15. Selecting a feature bank to read is side-effect
    // free for the device; we never write driver features/status.
    let read32 = |off: u64| unsafe { core::ptr::read_volatile((base + off) as *const u32) };
    let write32 =
        |off: u64, v: u32| unsafe { core::ptr::write_volatile((base + off) as *mut u32, v) };
    write32(0x00, 0);
    let features_lo = read32(0x04);
    write32(0x00, 1);
    let features_hi = read32(0x04);
    let num_queues = unsafe { core::ptr::read_volatile((base + 0x12) as *const u16) };
    let device_status = unsafe { core::ptr::read_volatile((base + 0x14) as *const u8) };
    let config_generation = unsafe { core::ptr::read_volatile((base + 0x15) as *const u8) };
    write32(0x00, 0); // restore feature select
    let probe = VirtioProbe {
        kind,
        features_lo,
        features_hi,
        num_queues,
        device_status,
        config_generation,
    };
    // A device with no queues or FAILED status is not probed-ok.
    if num_queues == 0 || device_status & 0x80 != 0 {
        let _ = writeln!(
            serial,
            "virtio probe: queues={} status={:#x}; not a usable device",
            num_queues, device_status
        );
        return None;
    }
    let _ = writeln!(
        serial,
        "virtio probe: {} {:04x}:{:02x}:{:02x}.{} caps={:?} common BAR{}+{:#x} features={:#010x}:{:#010x} version1={} queues={} status={:#x} gen={} notify_mult={}{}",
        kind.name(),
        dev.address.segment, dev.address.bus, dev.address.device, dev.address.function,
        &cap_types[..cap_type_count],
        common.bar, common.offset,
        features_hi, features_lo, probe.version1(), num_queues, device_status,
        config_generation, notify_multiplier,
        if enabled { " (mem decode enabled by probe)" } else { "" }
    );
    Some(probe)
}

fn probe_nvme(
    cfg: &mut HwConfig,
    dev: &PciDevice,
    serial: &mut Serial,
    summary: &mut PciSummary,
) -> bool {
    let Some((bar_idx, bar)) = dev.first_memory_bar() else {
        let _ = writeln!(serial, "nvme probe: no memory BAR; cannot probe");
        return false;
    };
    if bar.size < 0x1000 {
        let _ = writeln!(
            serial,
            "nvme probe: BAR{} size {:#x} too small for registers",
            bar_idx, bar.size
        );
        return false;
    }
    let enabled = ensure_memory_decode(cfg, dev);
    use crabby_kernel_core::pci::nvme_reg;
    let read32 = |off: u64| unsafe { core::ptr::read_volatile((bar.base + off) as *const u32) };
    let cap_raw = (read32(nvme_reg::CAP) as u64) | ((read32(nvme_reg::CAP + 4) as u64) << 32);
    let cap = parse_nvme_cap(cap_raw);
    let vs = parse_nvme_vs(read32(nvme_reg::VS));
    let cc_raw = read32(nvme_reg::CC);
    let cc = parse_nvme_cc(cc_raw);
    let csts = parse_nvme_csts(read32(nvme_reg::CSTS));
    let _ = writeln!(
        serial,
        "nvme probe: {:04x}:{:02x}:{:02x}.{} BAR{}={:#x} size={:#x} cap={:#x} mqes={} cqr={} dstrd={} (stride {}) css={:#x} mps={}..{} vs={}.{}.{} cc={:#x} (en={}) csts ready={} fatal={}{}",
        dev.address.segment, dev.address.bus, dev.address.device, dev.address.function,
        bar_idx, bar.base, bar.size, cap_raw, cap.mqes, cap.contiguous_queues_required,
        cap.dstrd, cap.doorbell_stride(), cap.css, cap.min_page_size(),
        cap.max_page_size(), vs.major, vs.minor, vs.tertiary, cc_raw, cc.enabled as u8,
        csts.ready, csts.fatal,
        if enabled { " (mem decode enabled by probe)" } else { "" }
    );
    // Ready and not fatal, sane version/queues: all-ones reads
    // or a dead controller are not a successful probe, and
    // summary fields are only written on success.
    let ok = vs.is_present()
        && vs.major >= 1
        && cap.max_queue_entries() > 1
        && cap.mps_coherent()
        && !csts.shutdown_reserved()
        && cap_raw != u64::MAX
        && csts.ready
        && !csts.fatal;
    if ok {
        summary.nvme_major = vs.major;
        summary.nvme_minor = vs.minor;
        summary.nvme_mqes = cap.mqes;
        summary.nvme_ready = csts.ready;
    }
    ok
}

/// Enumerate PCI, register devices with the driver registry under
/// probe policy, probe virtio/NVMe devices, log everything.
pub fn enumerate_and_probe(rsdp_addr: u64, serial: &mut Serial) -> PciSummary {
    let (ecam, ecam_windows) = discover_mcfg(rsdp_addr);
    let mut cfg = HwConfig { ecam };
    if ecam_windows > 0 {
        for entry in ecam.iter().flatten() {
            let _ = writeln!(
                serial,
                "pci: ECAM segment {} buses {}..={} at {:#x} (MCFG)",
                entry.segment, entry.start_bus, entry.end_bus, entry.base
            );
        }
    } else {
        let _ = writeln!(serial, "pci: no MCFG ECAM window; legacy CF8/CFC access");
    }

    let mut devices = [PciDevice::EMPTY; MAX_PCI_DEVICES];
    // Enumerate every ECAM window's root bus (not just the
    // first), merging into one device list; no MCFG -> CF8 bus 0.
    let mcfg_truncated = ecam_windows.saturating_sub(4);
    let mut stats = crabby_kernel_core::pci::EnumStats::default();
    let mut roots = [(0u16, 0u8); 4];
    let mut root_count = 0usize;
    for e in ecam.iter().flatten() {
        roots[root_count] = (e.segment, e.start_bus);
        root_count += 1;
    }
    if root_count == 0 {
        roots[0] = (0, 0);
        root_count = 1;
    }
    // BAR-overlap scratch in BSS, sized to the whole stored
    // inventory so the overlap count is always exact here.
    static mut BAR_SCRATCH: [BarInterval; MAX_PCI_DEVICES * 6] =
        [BarInterval::EMPTY; MAX_PCI_DEVICES * 6];
    for &(segment, start_bus) in &roots[..root_count] {
        let mut window_devices = [PciDevice::EMPTY; MAX_PCI_DEVICES];
        // SAFETY: single-threaded stage-1 enumeration; the
        // scratch is only borrowed for this call.
        let scratch = unsafe { &mut *core::ptr::addr_of_mut!(BAR_SCRATCH) };
        let w = enumerate_with_scratch(
            &mut cfg,
            segment,
            start_bus,
            true,
            &mut window_devices,
            scratch,
        );
        stats.buses_scanned += w.buses_scanned;
        stats.bridges += w.bridges;
        stats.truncated += w.truncated;
        stats.buses_dropped += w.buses_dropped;
        stats.header_anomalies += w.header_anomalies;
        stats.bar_overlaps += w.bar_overlaps;
        stats.bar_overlaps_incomplete |= w.bar_overlaps_incomplete;
        stats.restore_mismatches += w.restore_mismatches;
        for dev in &window_devices[..w.devices] {
            if devices[..stats.devices]
                .iter()
                .any(|d| d.address == dev.address)
            {
                continue;
            }
            if stats.devices < MAX_PCI_DEVICES {
                devices[stats.devices] = *dev;
                stats.devices += 1;
            } else {
                stats.truncated += 1;
            }
        }
    }
    let mut summary = PciSummary {
        devices: stats.devices,
        truncated: stats.truncated + mcfg_truncated,
        bridges: stats.bridges,
        buses: stats.buses_scanned,
        ecam_windows: ecam_windows.min(4),
        mcfg_truncated,
        ..PciSummary::default()
    };
    let _ = writeln!(
        serial,
        "pci: {} devices on {} buses ({} bridges, {} truncated, {} buses dropped, {} header anomalies, {} BAR overlaps{}, {} restore mismatches)",
        stats.devices, stats.buses_scanned, stats.bridges, stats.truncated,
        stats.buses_dropped, stats.header_anomalies, stats.bar_overlaps,
        if stats.bar_overlaps_incomplete {
            " (incomplete: BARs past overlap scratch)"
        } else {
            ""
        },
        stats.restore_mismatches
    );

    // Registry binding under probe policy: MMIO + port I/O only.
    // DMA/IRQ withheld until IOMMU + MSI rungs; denied is the
    // correct, logged outcome for storage/net drivers today.
    let mut registry: Registry<16, MAX_PCI_DEVICES> = Registry::new();
    for d in builtin::ALL {
        let _ = registry.register_driver(*d);
    }
    let policy = Capabilities::MMIO.union(Capabilities::PORT_IO);

    for dev in &devices[..stats.devices] {
        let idx = registry
            .register_device(DeviceDescriptor {
                bus: Bus::Pci,
                pci_id: Some(dev.id),
                pci_address: Some(dev.address),
                named_id: "",
                label: "pci",
            })
            .ok();
        let binding = idx.map(|i| registry.bind(i, policy));
        let binding_text = match binding {
            Some(BindingState::Bound { driver, stage, .. }) => {
                // Probe-only is not operating support: count it
                // separately from bound prototype drivers.
                if stage == DriverStage::ProbeOnly {
                    summary.probe_only += 1;
                } else {
                    summary.bound += 1;
                }
                registry.driver(driver).map(|d| d.name).unwrap_or("?")
            }
            Some(BindingState::Ambiguous { .. }) => {
                summary.ambiguous += 1;
                "-"
            }
            Some(BindingState::Denied { driver, .. }) => {
                summary.denied += 1;
                registry.driver(driver).map(|d| d.name).unwrap_or("?")
            }
            Some(BindingState::DesignOnly { driver, .. }) => {
                summary.design_only += 1;
                registry.driver(driver).map(|d| d.name).unwrap_or("?")
            }
            _ => {
                summary.unmatched += 1;
                "-"
            }
        };
        let binding_kind = match binding {
            Some(BindingState::Bound {
                stage: DriverStage::ProbeOnly,
                ..
            }) => "probe-only(not operating)",
            Some(BindingState::Bound { .. }) => "bound",
            Some(BindingState::Ambiguous { .. }) => "ambiguous(tied drivers)",
            Some(BindingState::Denied { .. }) => "denied(no DMA/IRQ policy)",
            Some(BindingState::DesignOnly { .. }) => "design-only(not bound)",
            _ => "unmatched",
        };
        let bar0 = dev.bars[0];
        let _ = writeln!(
            serial,
            "pci {:04x}:{:02x}:{:02x}.{} {:04x}:{:04x} class {:02x}/{:02x}/{:02x} {} hdr{} cmd={:#x} bar0={:#x} irq pin{} line{} -> {} {}",
            dev.address.segment, dev.address.bus, dev.address.device, dev.address.function,
            dev.id.vendor, dev.id.device, dev.id.class, dev.id.subclass, dev.id.prog_if,
            dev.id.class_name(), dev.header_type, dev.command,
            match bar0 {
                Some(b) => b.base,
                None => 0,
            },
            dev.interrupt_pin, dev.interrupt_line, binding_kind, binding_text
        );

        if virtio_kind(&dev.id).is_some() {
            if let Some(probe) = probe_virtio(&mut cfg, dev, serial) {
                summary.virtio_probed += 1;
                summary.virtio_version1 |= probe.version1();
                match probe.kind {
                    VirtioKind::Network => summary.virtio_net = true,
                    VirtioKind::Block => summary.virtio_blk = true,
                    _ => {}
                }
            }
        }
        if dev.id.is_nvme() && probe_nvme(&mut cfg, dev, serial, &mut summary) {
            summary.nvme_probed = true;
        }
    }
    // Quiesce every enumerated function: clear bus-master and
    // decode, disable MSI/MSI-X firmware may have armed, verify
    // by readback. Registry says DMA denied; hardware must too.
    for dev in &devices[..stats.devices] {
        let mut caps = [Capability { id: 0, offset: 0 }; 24];
        let (cap_count, _) = walk_capabilities(&mut cfg, dev.address, dev.cap_ptr, &mut caps);
        for cap in &caps[..cap_count] {
            if cap.id == cap_id::MSI {
                let ctrl = cfg.read32(dev.address, cap.offset as u16);
                cfg.write32(dev.address, cap.offset as u16, ctrl & !(1 << 16));
            } else if cap.id == cap_id::MSI_X {
                let ctrl = cfg.read32(dev.address, cap.offset as u16);
                cfg.write32(dev.address, cap.offset as u16, ctrl & !(1 << 31));
            }
        }
        let cmd_status = cfg.read32(dev.address, 0x04);
        cfg.write32(dev.address, 0x04, (cmd_status & 0xFFFF & !0x7) | (1 << 10));
        let after = cfg.read32(dev.address, 0x04) & 0x7;
        if after != 0 {
            summary.quiesce_failures += 1;
            let _ = writeln!(
                serial,
                "pci quiesce FAILED {:04x}:{:02x}:{:02x}.{} cmd low bits {:#x}",
                dev.address.segment,
                dev.address.bus,
                dev.address.device,
                dev.address.function,
                after
            );
        }
    }
    let _ = writeln!(
        serial,
        "pci registry: bound={} probe_only={} ambiguous={} denied={} design_only={} unmatched={} (probe policy MMIO|PORT_IO)",
        summary.bound, summary.probe_only, summary.ambiguous, summary.denied,
        summary.design_only, summary.unmatched
    );
    summary
}
