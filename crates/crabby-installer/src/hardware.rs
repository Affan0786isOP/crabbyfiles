//! Install-relevant hardware inventory (Leap 6): storage,
//! network, display and input devices from PCI sysfs facts,
//! with driver-binding verdicts.
//!
//! Why: an installer that cannot tell whether the target
//! machine's NVMe controller, Wi-Fi card or GPU has a bound
//! kernel driver will happily plan an install that boots to
//! no disk, no network or a black screen. This module is the
//! read-only detection half: pure classification over
//! sysfs-style facts (fixture-tested) plus one impure reader
//! for `/sys/bus/pci/devices` on Linux. It never loads
//! modules, never writes sysfs, and never claims a device
//! "works" — a bound driver is reported as bound, with the
//! honest limit that firmware blobs (e.g. Wi-Fi) can still
//! be missing from the image.

/// PCI facts for one device, as read from
/// `/sys/bus/pci/devices/<addr>/` (`vendor`, `device`,
/// `class`, `driver` symlink target basename).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PciFacts {
    pub address: String,
    pub vendor: u16,
    pub device: u16,
    /// PCI class code, 24-bit (`0x010802` = NVMe storage).
    pub class: u32,
    /// Bound driver name, `None` when unbound.
    pub driver: Option<String>,
}

/// Install-relevant device categories. Everything else is
/// `Other` and never blocks an install plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Storage,
    NetworkWired,
    NetworkWireless,
    Display,
    Input,
    Other,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Storage => "storage",
            Category::NetworkWired => "network (wired)",
            Category::NetworkWireless => "network (wireless)",
            Category::Display => "display",
            Category::Input => "input",
            Category::Other => "other",
        }
    }
    /// Categories where an unbound driver can strand the
    /// installed system (no disk / no network / no picture).
    pub fn install_critical(self) -> bool {
        matches!(
            self,
            Category::Storage
                | Category::NetworkWired
                | Category::NetworkWireless
                | Category::Display
        )
    }
}

/// Classify by PCI base/sub class. Wireless is network
/// class with subclass 0x80 (other) is *not* assumed
/// wireless; only the well-known wireless subclasses and
/// the dedicated wireless base class count, so an unknown
/// network device is reported wired/other honestly rather
/// than guessed.
pub fn categorize(class: u32) -> Category {
    let base = (class >> 16) & 0xff;
    let sub = (class >> 8) & 0xff;
    match (base, sub) {
        (0x01, _) => Category::Storage,
        (0x02, 0x00) => Category::NetworkWired,
        // 0x0280 in class-code terms: network/other is where
        // most Wi-Fi controllers live, but so do oddball
        // devices; the dedicated wireless controller base
        // class 0x0d is unambiguous.
        (0x0d, _) => Category::NetworkWireless,
        (0x02, _) => Category::NetworkWired,
        (0x03, _) => Category::Display,
        (0x09, _) | (0x0c, 0x03) => Category::Input, // input devices + USB host
        _ => Category::Other,
    }
}

/// One inventoried device with its verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventoried {
    pub facts: PciFacts,
    pub category: Category,
    /// Human verdict; never claims more than "driver bound".
    pub verdict: String,
    /// True when install-critical and no driver is bound:
    /// the plan must warn before promising a working system.
    pub blocks_confident_install: bool,
}

pub fn inventory(devices: &[PciFacts]) -> Vec<Inventoried> {
    devices
        .iter()
        .map(|d| {
            let category = categorize(d.class);
            let (verdict, blocks) = match (&d.driver, category.install_critical()) {
                (Some(driver), _) => (
                    format!("driver bound: {driver} (firmware blobs, if any, not verified)"),
                    false,
                ),
                (None, true) => (
                    "NO DRIVER BOUND: installed system may lack this device; \
                     check kernel/firmware support before installing"
                        .into(),
                    true,
                ),
                (None, false) => ("no driver bound (not install-critical)".into(), false),
            };
            Inventoried {
                facts: d.clone(),
                category,
                verdict,
                blocks_confident_install: blocks,
            }
        })
        .collect()
}

/// Parse a sysfs hex value (`0x8086\n`) into u32.
pub fn parse_sysfs_hex(text: &str) -> Option<u32> {
    let t = text.trim().strip_prefix("0x")?;
    u32::from_str_radix(t, 16).ok()
}

/// Firmware facts for the boot story: UEFI vs BIOS and
/// whether Secure Boot state is even readable. We report
/// presence, never toggle anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmwareFacts {
    pub uefi: bool,
    /// SecureBoot EFI variable present (value not trusted
    /// here: reading it needs the variable format, and the
    /// installer must not claim a Secure Boot story it has
    /// not verified).
    pub secure_boot_var_present: bool,
}

pub fn firmware_verdict(f: &FirmwareFacts) -> String {
    match (f.uefi, f.secure_boot_var_present) {
        (true, true) => "UEFI; SecureBoot variable present (state unverified, \
                         shim signing is Debian's, Crabby binaries unsigned)"
            .into(),
        (true, false) => "UEFI; no SecureBoot variable visible".into(),
        (false, _) => "BIOS/legacy boot; GRUB to MBR, no Secure Boot".into(),
    }
}

/// Read-only live inventory (Linux). Empty + note elsewhere.
pub struct HardwareReport {
    pub devices: Vec<Inventoried>,
    pub firmware: FirmwareFacts,
    pub note: String,
}

pub fn probe_hardware() -> HardwareReport {
    #[cfg(target_os = "linux")]
    {
        let mut facts = Vec::new();
        if let Ok(rd) = std::fs::read_dir("/sys/bus/pci/devices") {
            for e in rd.flatten() {
                let address = e.file_name().to_string_lossy().into_owned();
                let base = format!("/sys/bus/pci/devices/{address}");
                let read =
                    |p: &str| std::fs::read_to_string(format!("{base}/{p}")).unwrap_or_default();
                let (Some(vendor), Some(device), Some(class)) = (
                    parse_sysfs_hex(&read("vendor")),
                    parse_sysfs_hex(&read("device")),
                    parse_sysfs_hex(&read("class")),
                ) else {
                    continue;
                };
                let driver = std::fs::read_link(format!("{base}/driver"))
                    .ok()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
                facts.push(PciFacts {
                    address,
                    vendor: vendor as u16,
                    device: device as u16,
                    class,
                    driver,
                });
            }
        }
        facts.sort_by(|a, b| a.address.cmp(&b.address));
        let firmware = FirmwareFacts {
            uefi: std::path::Path::new("/sys/firmware/efi").is_dir(),
            secure_boot_var_present: std::fs::read_dir("/sys/firmware/efi/efivars")
                .map(|rd| {
                    rd.flatten()
                        .any(|e| e.file_name().to_string_lossy().starts_with("SecureBoot-"))
                })
                .unwrap_or(false),
        };
        let devices = inventory(&facts);
        let blocking = devices
            .iter()
            .filter(|d| d.blocks_confident_install)
            .count();
        HardwareReport {
            note: format!(
                "probed {} PCI device(s) read-only; {} install-critical device(s) without a bound driver",
                devices.len(),
                blocking
            ),
            devices,
            firmware,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        HardwareReport {
            devices: Vec::new(),
            firmware: FirmwareFacts {
                uefi: false,
                secure_boot_var_present: false,
            },
            note: "hardware probing is Linux-only in this prototype".into(),
        }
    }
}

pub fn render_report(report: &HardwareReport) -> String {
    let mut out = format!(
        "{}\nfirmware: {}\n",
        report.note,
        firmware_verdict(&report.firmware)
    );
    for d in &report.devices {
        if d.category == Category::Other && !d.blocks_confident_install {
            continue; // keep the install report focused
        }
        out.push_str(&format!(
            "{} {:04x}:{:04x} {} — {}\n",
            d.facts.address,
            d.facts.vendor,
            d.facts.device,
            d.category.label(),
            d.verdict
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(class: u32, driver: Option<&str>) -> PciFacts {
        PciFacts {
            address: "0000:00:00.0".into(),
            vendor: 0x8086,
            device: 0x1234,
            class,
            driver: driver.map(|s| s.to_string()),
        }
    }

    #[test]
    fn categories_from_class_codes() {
        assert_eq!(categorize(0x010802), Category::Storage); // NVMe
        assert_eq!(categorize(0x010601), Category::Storage); // SATA AHCI
        assert_eq!(categorize(0x020000), Category::NetworkWired);
        assert_eq!(categorize(0x0d2000), Category::NetworkWireless);
        assert_eq!(categorize(0x030000), Category::Display); // VGA
        assert_eq!(categorize(0x0c0330), Category::Input); // USB xHCI host
        assert_eq!(categorize(0x060000), Category::Other); // host bridge
    }

    #[test]
    fn unbound_critical_device_blocks_confidence() {
        let inv = inventory(&[dev(0x010802, None), dev(0x030000, Some("i915"))]);
        assert!(inv[0].blocks_confident_install);
        assert!(inv[0].verdict.contains("NO DRIVER BOUND"));
        assert!(!inv[1].blocks_confident_install);
        assert!(inv[1].verdict.contains("firmware blobs"));
    }

    #[test]
    fn unbound_other_device_is_not_a_blocker() {
        let inv = inventory(&[dev(0x060000, None)]);
        assert!(!inv[0].blocks_confident_install);
    }

    #[test]
    fn sysfs_hex_parsing() {
        assert_eq!(parse_sysfs_hex("0x8086\n"), Some(0x8086));
        assert_eq!(parse_sysfs_hex("8086"), None);
        assert_eq!(parse_sysfs_hex("0xzz"), None);
        assert_eq!(parse_sysfs_hex(""), None);
    }

    #[test]
    fn firmware_verdicts_are_honest() {
        let uefi_sb = FirmwareFacts {
            uefi: true,
            secure_boot_var_present: true,
        };
        assert!(firmware_verdict(&uefi_sb).contains("unverified"));
        let bios = FirmwareFacts {
            uefi: false,
            secure_boot_var_present: false,
        };
        assert!(firmware_verdict(&bios).contains("BIOS"));
    }
}
