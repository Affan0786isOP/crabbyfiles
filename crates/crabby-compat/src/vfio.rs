//! VFIO / GPU-passthrough *planning*: IOMMU-group probing from an
//! injectable sysfs root and a validated passthrough plan (QEMU
//! `vfio-pci` device fragments plus host preparation/restore steps).
//!
//! Honest scope: this probes and plans. It never unbinds a host
//! driver, writes to sysfs, loads a module, or starts QEMU — the
//! preparation steps are data for a future privileged executor to
//! re-validate at run time, exactly like the other plans in this
//! crate. Real passthrough (IOMMU hardware, ACS behaviour, guest
//! driver reset quirks) is unproven until run on a real host.
//!
//! The rules that matter and are enforced here:
//! - An IOMMU group cannot be split: every non-bridge device in a
//!   requested device's group must be passed through together, or
//!   the plan is refused naming the missing siblings.
//! - The boot VGA (the host's own display) is never passed through.
//! - PCI bridges in a group are exempt: they stay on the host and
//!   need no `vfio-pci` device fragment.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// PCI address `domain:bus:slot.function`, all hex.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PciAddress {
    pub domain: u16,
    pub bus: u8,
    pub slot: u8,
    pub function: u8,
}

impl PciAddress {
    /// Parse `0000:01:00.0` or the short `01:00.0` (domain 0).
    /// Slot must be < 32 and function < 8, as on real hardware.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (domain, rest) = match text.split(':').collect::<Vec<_>>().as_slice() {
            [bus, slot_fn] => (0u16, format!("{bus}:{slot_fn}")),
            [domain, bus, slot_fn] => {
                let domain = parse_hex::<u16>(domain)
                    .ok_or_else(|| format!("bad PCI domain in {text:?}"))?;
                (domain, format!("{bus}:{slot_fn}"))
            }
            _ => return Err(format!("bad PCI address {text:?}")),
        };
        let (bus, slot_fn) = rest
            .split_once(':')
            .ok_or_else(|| format!("bad PCI address {text:?}"))?;
        let (slot, function) = slot_fn
            .split_once('.')
            .ok_or_else(|| format!("PCI address {text:?} has no function"))?;
        let bus = parse_hex::<u8>(bus).ok_or_else(|| format!("bad PCI bus in {text:?}"))?;
        let slot = parse_hex::<u8>(slot).ok_or_else(|| format!("bad PCI slot in {text:?}"))?;
        let function =
            parse_hex::<u8>(function).ok_or_else(|| format!("bad PCI function in {text:?}"))?;
        if slot >= 32 {
            return Err(format!("PCI slot {slot} out of range in {text:?}"));
        }
        if function >= 8 {
            return Err(format!("PCI function {function} out of range in {text:?}"));
        }
        Ok(Self {
            domain,
            bus,
            slot,
            function,
        })
    }

    /// QEMU `host=` form: short when the domain is 0.
    pub fn qemu_host(self) -> String {
        if self.domain == 0 {
            format!("{:02x}:{:02x}.{}", self.bus, self.slot, self.function)
        } else {
            format!(
                "{:04x}:{:02x}:{:02x}.{}",
                self.domain, self.bus, self.slot, self.function
            )
        }
    }
}

impl std::fmt::Display for PciAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:04x}:{:02x}:{:02x}.{}",
            self.domain, self.bus, self.slot, self.function
        )
    }
}

fn parse_hex<T>(text: &str) -> Option<T>
where
    T: TryFrom<u32>,
{
    if text.is_empty() || text.len() > 4 || !text.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    T::try_from(u32::from_str_radix(text, 16).ok()?).ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PciDevice {
    pub address: PciAddress,
    pub vendor_id: u16,
    pub device_id: u16,
    /// Full 24-bit class code (base/sub/programming-interface).
    pub class_code: u32,
    /// Currently bound host driver, if any (`vfio-pci` included).
    pub driver: Option<String>,
    /// The host's boot display; never passable.
    pub boot_vga: bool,
}

impl PciDevice {
    pub fn class_base(&self) -> u8 {
        (self.class_code >> 16) as u8
    }
    /// Bridges (class base 0x06) stay on the host; a group does not
    /// need them passed through.
    pub fn is_bridge(&self) -> bool {
        self.class_base() == 0x06
    }
    pub fn is_display(&self) -> bool {
        self.class_base() == 0x03
    }
    pub fn describe(&self) -> String {
        format!(
            "{} {:04x}:{:04x} class {:06x}{}",
            self.address,
            self.vendor_id,
            self.device_id,
            self.class_code,
            match &self.driver {
                Some(d) => format!(" driver={d}"),
                None => " driver=none".to_string(),
            }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IommuGroup {
    pub id: u32,
    pub devices: Vec<PciDevice>,
}

/// Probe `<sysfs>/kernel/iommu_groups/*/devices/*`. A missing
/// directory means no IOMMU groups are exposed (IOMMU off or
/// unsupported) and yields an empty list, never a guess. Counts
/// are capped so a hostile or corrupt tree cannot blow up memory.
pub fn probe_iommu_groups(sysfs_root: &Path) -> Vec<IommuGroup> {
    const MAX_GROUPS: usize = 4096;
    const MAX_DEVICES_PER_GROUP: usize = 256;
    let root = sysfs_root.join("kernel/iommu_groups");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut groups = Vec::new();
    for entry in entries.flatten() {
        if groups.len() >= MAX_GROUPS {
            break;
        }
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let devices_dir = entry.path().join("devices");
        let Ok(dev_entries) = std::fs::read_dir(&devices_dir) else {
            continue;
        };
        let mut devices = Vec::new();
        for dev in dev_entries.flatten() {
            if devices.len() >= MAX_DEVICES_PER_GROUP {
                break;
            }
            let Some(address) = dev
                .file_name()
                .to_str()
                .and_then(|n| PciAddress::parse(n).ok())
            else {
                continue;
            };
            let dir = dev.path();
            let read_hex = |name: &str| -> u32 {
                std::fs::read_to_string(dir.join(name))
                    .ok()
                    .and_then(|s| {
                        let s = s.trim().strip_prefix("0x").unwrap_or(s.trim());
                        u32::from_str_radix(s, 16).ok()
                    })
                    .unwrap_or(0)
            };
            let driver = std::fs::read_link(dir.join("driver"))
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .filter(|d| !d.is_empty());
            let boot_vga = std::fs::read_to_string(dir.join("boot_vga"))
                .map(|s| s.trim() == "1")
                .unwrap_or(false);
            devices.push(PciDevice {
                address,
                vendor_id: read_hex("vendor") as u16,
                device_id: read_hex("device") as u16,
                class_code: read_hex("class"),
                driver,
                boot_vga,
            });
        }
        devices.sort_by_key(|d| d.address);
        groups.push(IommuGroup { id, devices });
    }
    groups.sort_by_key(|g| g.id);
    groups
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VfioStep {
    /// argv only, never a shell; planned, not executed here.
    Command(Vec<String>),
    /// A sysfs write a privileged executor would perform.
    WriteFile {
        path: String,
        contents: String,
    },
    Note(String),
}

impl VfioStep {
    pub fn describe(&self) -> String {
        match self {
            Self::Command(argv) => format!("run: {}", argv.join(" ")),
            Self::WriteFile { path, contents } => {
                format!("write {contents:?} to {path}")
            }
            Self::Note(text) => format!("note: {text}"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PassthroughRequest {
    pub devices: Vec<PciAddress>,
    /// Device to mark `x-vga=on` (primary GPU); must be requested
    /// and a display-class device.
    pub primary_gpu: Option<PciAddress>,
    /// Optional option-ROM file per device (absolute path).
    pub romfiles: BTreeMap<PciAddress, PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassthroughPlan {
    pub devices: Vec<PciDevice>,
    /// QEMU arguments, e.g. `-device vfio-pci,host=01:00.0`.
    pub qemu_args: Vec<String>,
    pub prepare_steps: Vec<VfioStep>,
    pub restore_steps: Vec<VfioStep>,
    pub warnings: Vec<String>,
}

/// Validate a passthrough request against probed IOMMU groups and
/// build the plan. All problems are collected, not just the first.
pub fn plan_passthrough(
    request: &PassthroughRequest,
    groups: &[IommuGroup],
) -> Result<PassthroughPlan, Vec<String>> {
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    if request.devices.is_empty() {
        errors.push("no devices requested for passthrough".into());
    }
    let mut requested: Vec<PciAddress> = Vec::new();
    for addr in &request.devices {
        if requested.contains(addr) {
            errors.push(format!("device {addr} requested twice"));
        } else {
            requested.push(*addr);
        }
    }
    let find = |addr: PciAddress| -> Option<(&IommuGroup, &PciDevice)> {
        groups
            .iter()
            .find_map(|g| g.devices.iter().find(|d| d.address == addr).map(|d| (g, d)))
    };
    let mut devices: Vec<PciDevice> = Vec::new();
    for addr in &requested {
        match find(*addr) {
            None => errors.push(format!(
                "device {addr} is in no IOMMU group (IOMMU off, or wrong address)"
            )),
            Some((group, device)) => {
                if device.boot_vga {
                    errors.push(format!(
                        "device {addr} is the host boot VGA; refusing to pass through the host display"
                    ));
                }
                if device.is_bridge() {
                    errors.push(format!(
                        "device {addr} is a PCI bridge; bridges stay on the host and are not passed through"
                    ));
                }
                // Whole-group rule: non-bridge siblings must come too.
                let missing: Vec<String> = group
                    .devices
                    .iter()
                    .filter(|d| !d.is_bridge() && !requested.contains(&d.address))
                    .map(|d| d.address.to_string())
                    .collect();
                if !missing.is_empty() {
                    errors.push(format!(
                        "IOMMU group {} cannot be split: also request {}",
                        group.id,
                        missing.join(", ")
                    ));
                }
                devices.push(device.clone());
            }
        }
    }
    if let Some(primary) = request.primary_gpu {
        match devices.iter().find(|d| d.address == primary) {
            None => errors.push(format!(
                "primary GPU {primary} is not in the requested devices"
            )),
            Some(d) if !d.is_display() => errors.push(format!(
                "primary GPU {primary} is not a display-class device (class {:06x})",
                d.class_code
            )),
            Some(_) => warnings.push(
                "x-vga=on makes the guest treat this as its primary GPU; it needs OVMF firmware and the host must not be using the device".into(),
            ),
        }
    }
    for (addr, rom) in &request.romfiles {
        if !requested.contains(addr) {
            errors.push(format!("romfile given for unrequested device {addr}"));
        }
        if !rom.is_absolute() {
            errors.push(format!(
                "romfile for {addr} must be an absolute path: {}",
                rom.display()
            ));
        }
        if rom.to_string_lossy().contains(',') {
            errors.push(format!(
                "romfile path for {addr} contains a comma, which QEMU argument parsing would split: {}",
                rom.display()
            ));
        } else if rom.is_absolute() && !rom.is_file() {
            warnings.push(format!(
                "romfile for {addr} does not exist yet: {}",
                rom.display()
            ));
        }
    }
    if !errors.is_empty() {
        // Deduplicate whole-group errors repeated per sibling.
        errors.sort();
        errors.dedup();
        return Err(errors);
    }
    devices.sort_by_key(|d| d.address);

    // QEMU device fragments. A slot with several requested
    // functions needs multifunction=on on function 0.
    let mut qemu_args: Vec<String> = Vec::new();
    for device in &devices {
        let mut frag = format!("vfio-pci,host={}", device.address.qemu_host());
        let siblings = devices
            .iter()
            .filter(|d| {
                d.address.domain == device.address.domain
                    && d.address.bus == device.address.bus
                    && d.address.slot == device.address.slot
            })
            .count();
        if siblings > 1 && device.address.function == 0 {
            frag.push_str(",multifunction=on");
        }
        if request.primary_gpu == Some(device.address) {
            frag.push_str(",x-vga=on");
        }
        if let Some(rom) = request.romfiles.get(&device.address) {
            frag.push_str(&format!(",romfile={}", rom.display()));
        }
        qemu_args.push("-device".into());
        qemu_args.push(frag);
    }

    // Preparation: load vfio-pci, then per device point
    // driver_override at vfio-pci and rebind. Restore reverses it
    // (clear override, rebind to the original driver when known).
    let mut prepare_steps = vec![VfioStep::Command(vec![
        "modprobe".into(),
        "vfio-pci".into(),
    ])];
    let mut restore_steps: Vec<VfioStep> = Vec::new();
    for device in &devices {
        let sysfs = format!("/sys/bus/pci/devices/{}", device.address);
        match device.driver.as_deref() {
            Some("vfio-pci") => {
                prepare_steps.push(VfioStep::Note(format!(
                    "{} is already bound to vfio-pci",
                    device.address
                )));
            }
            other => {
                if let Some(driver) = other {
                    warnings.push(format!(
                        "{} is bound to host driver {driver}; the host loses it while the VM runs",
                        device.address
                    ));
                }
                prepare_steps.push(VfioStep::WriteFile {
                    path: format!("{sysfs}/driver_override"),
                    contents: "vfio-pci".into(),
                });
                if other.is_some() {
                    prepare_steps.push(VfioStep::WriteFile {
                        path: format!("{sysfs}/driver/unbind"),
                        contents: device.address.to_string(),
                    });
                }
                prepare_steps.push(VfioStep::WriteFile {
                    path: "/sys/bus/pci/drivers/vfio-pci/bind".into(),
                    contents: device.address.to_string(),
                });
                restore_steps.push(VfioStep::WriteFile {
                    path: format!("{sysfs}/driver_override"),
                    contents: String::new(),
                });
                restore_steps.push(VfioStep::WriteFile {
                    path: format!("{sysfs}/driver/unbind"),
                    contents: device.address.to_string(),
                });
                match other {
                    Some(driver) => restore_steps.push(VfioStep::WriteFile {
                        path: format!("/sys/bus/pci/drivers/{driver}/bind"),
                        contents: device.address.to_string(),
                    }),
                    None => restore_steps.push(VfioStep::Note(format!(
                        "{} had no host driver; nothing to rebind on restore",
                        device.address
                    ))),
                }
            }
        }
    }
    Ok(PassthroughPlan {
        devices,
        qemu_args,
        prepare_steps,
        restore_steps,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detection::testutil::fixture_dir;

    fn addr(s: &str) -> PciAddress {
        PciAddress::parse(s).unwrap()
    }

    fn device(address: &str, class_code: u32, driver: Option<&str>) -> PciDevice {
        PciDevice {
            address: addr(address),
            vendor_id: 0x10de,
            device_id: 0x2684,
            class_code,
            driver: driver.map(str::to_string),
            boot_vga: false,
        }
    }

    /// GPU + its audio function in group 12, a bridge alongside,
    /// and an unrelated NIC in group 13.
    fn groups() -> Vec<IommuGroup> {
        vec![
            IommuGroup {
                id: 12,
                devices: vec![
                    device("0000:01:00.0", 0x030000, Some("nvidia")),
                    device("0000:01:00.1", 0x040300, Some("snd_hda_intel")),
                    device("0000:00:01.0", 0x060400, Some("pcieport")),
                ],
            },
            IommuGroup {
                id: 13,
                devices: vec![device("0000:02:00.0", 0x020000, None)],
            },
        ]
    }

    #[test]
    fn pci_address_parsing() {
        assert_eq!(addr("01:00.0"), addr("0000:01:00.0"));
        assert_eq!(addr("0000:01:00.0").to_string(), "0000:01:00.0");
        assert_eq!(addr("0000:01:00.0").qemu_host(), "01:00.0");
        assert_eq!(addr("0001:01:00.0").qemu_host(), "0001:01:00.0");
        for bad in [
            "",
            "01:00",
            "01:20.0",
            "01:00.8",
            "zz:00.0",
            "1:2:3:4.5",
            "01:00.0.1",
        ] {
            assert!(PciAddress::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn whole_group_enforced_bridges_exempt() {
        let req = PassthroughRequest {
            devices: vec![addr("01:00.0")],
            ..Default::default()
        };
        let err = plan_passthrough(&req, &groups()).unwrap_err();
        assert_eq!(err.len(), 1, "{err:?}");
        assert!(err[0].contains("cannot be split") && err[0].contains("0000:01:00.1"));

        let req = PassthroughRequest {
            devices: vec![addr("01:00.0"), addr("01:00.1")],
            primary_gpu: Some(addr("01:00.0")),
            ..Default::default()
        };
        let plan = plan_passthrough(&req, &groups()).unwrap();
        assert_eq!(
            plan.qemu_args,
            vec![
                "-device",
                "vfio-pci,host=01:00.0,multifunction=on,x-vga=on",
                "-device",
                "vfio-pci,host=01:00.1",
            ]
        );
        // modprobe + override/unbind/bind per device; warnings name
        // both host drivers being taken away.
        assert_eq!(plan.prepare_steps.len(), 1 + 3 + 3);
        assert!(plan.warnings.iter().any(|w| w.contains("nvidia")));
        assert!(plan.warnings.iter().any(|w| w.contains("snd_hda_intel")));
        // Restore rebinds the original drivers.
        assert!(plan
            .restore_steps
            .iter()
            .any(|s| s.describe().contains("/drivers/nvidia/bind")));
    }

    #[test]
    fn refusals() {
        let mut g = groups();
        g[0].devices[0].boot_vga = true;
        let req = PassthroughRequest {
            devices: vec![addr("01:00.0"), addr("01:00.1")],
            ..Default::default()
        };
        let err = plan_passthrough(&req, &g).unwrap_err();
        assert!(err.iter().any(|e| e.contains("boot VGA")), "{err:?}");

        // Unknown, duplicate, bridge, empty, bad primary, bad romfile.
        let cases: Vec<PassthroughRequest> = vec![
            PassthroughRequest::default(),
            PassthroughRequest {
                devices: vec![addr("03:00.0")],
                ..Default::default()
            },
            PassthroughRequest {
                devices: vec![addr("02:00.0"), addr("02:00.0")],
                ..Default::default()
            },
            PassthroughRequest {
                devices: vec![addr("00:01.0")],
                ..Default::default()
            },
            PassthroughRequest {
                devices: vec![addr("02:00.0")],
                primary_gpu: Some(addr("02:00.0")),
                ..Default::default()
            },
            PassthroughRequest {
                devices: vec![addr("02:00.0")],
                romfiles: [(addr("02:00.0"), PathBuf::from("relative.rom"))]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        ];
        for req in cases {
            assert!(plan_passthrough(&req, &groups()).is_err(), "{req:?}");
        }
    }

    #[test]
    fn already_vfio_and_driverless_devices() {
        let g = vec![IommuGroup {
            id: 1,
            devices: vec![
                device("0000:05:00.0", 0x030000, Some("vfio-pci")),
                device("0000:06:00.0", 0x020000, None),
            ],
        }];
        // Separate groups would be cleaner, but same-group also
        // proves both step shapes in one plan.
        let req = PassthroughRequest {
            devices: vec![addr("05:00.0"), addr("06:00.0")],
            romfiles: [(addr("05:00.0"), PathBuf::from("/opt/gpu.rom"))]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let plan = plan_passthrough(&req, &g).unwrap();
        assert!(plan.qemu_args[1].ends_with(",romfile=/opt/gpu.rom"));
        assert!(plan
            .prepare_steps
            .iter()
            .any(|s| s.describe().contains("already bound")));
        // Driverless: override + bind, no unbind in prepare.
        let unbinds = plan
            .prepare_steps
            .iter()
            .filter(|s| s.describe().contains("driver/unbind"))
            .count();
        assert_eq!(unbinds, 0);
        assert!(plan.warnings.iter().any(|w| w.contains("does not exist")));
    }

    #[test]
    fn probe_sysfs_fixture() {
        let root = fixture_dir("vfio");
        let dev = root.join("kernel/iommu_groups/12/devices/0000:01:00.0");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(dev.join("vendor"), "0x10de\n").unwrap();
        std::fs::write(dev.join("device"), "0x2684\n").unwrap();
        std::fs::write(dev.join("class"), "0x030000\n").unwrap();
        std::fs::write(dev.join("boot_vga"), "1\n").unwrap();
        let drivers = root.join("bus/pci/drivers/nvidia");
        std::fs::create_dir_all(&drivers).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&drivers, dev.join("driver")).unwrap();
        // Junk entries are skipped, not fatal.
        std::fs::create_dir_all(root.join("kernel/iommu_groups/junk/devices")).unwrap();

        let groups = probe_iommu_groups(&root);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, 12);
        let d = &groups[0].devices[0];
        assert_eq!(d.vendor_id, 0x10de);
        assert!(d.is_display() && d.boot_vga);
        #[cfg(unix)]
        assert_eq!(d.driver.as_deref(), Some("nvidia"));
        // No IOMMU tree at all: empty, honest.
        assert!(probe_iommu_groups(&root.join("nowhere")).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
