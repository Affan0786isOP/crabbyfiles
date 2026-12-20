//! Bridge between a registered seamless-VM spec and VFIO
//! passthrough: turn the spec's recorded VFIO devices into a
//! [`PassthroughRequest`], and report each device's current
//! host-side readiness from a sysfs snapshot.
//!
//! Honest scope: status is a read-only probe of an injectable
//! sysfs root (IOMMU-group membership, bound driver, boot-VGA
//! flag). It never unbinds a driver, writes to sysfs, or starts
//! QEMU, and a `Ready` device is not proof QEMU can start —
//! group completeness, permissions, ROM/reset quirks, and the
//! rest of the VM plan are validated elsewhere.

use std::path::Path;

use crate::textfmt::esc_display;
use crate::vfio::{probe_iommu_groups, PassthroughRequest, PciAddress};
use crate::vm::SeamlessVmSpec;

/// Build the passthrough request recorded in a VM spec.
///
/// A spec with no VFIO devices has nothing to pass through, so
/// this is an error naming the remedy (re-registering the VM
/// with `--vfio-device`) rather than an empty request a caller
/// might mistake for "ready". ROM files are not recorded in the
/// spec, so the request's `romfiles` map is always empty.
pub fn request_from_spec(spec: &SeamlessVmSpec) -> Result<PassthroughRequest, String> {
    if spec.vfio_devices.is_empty() {
        return Err(format!(
            "vm {:?} has no VFIO devices recorded; re-register it with --vfio-device to add one",
            spec.name
        ));
    }
    Ok(PassthroughRequest {
        devices: spec.vfio_devices.clone(),
        primary_gpu: spec.vfio_primary_gpu,
        romfiles: Default::default(),
    })
}

/// Host-side readiness of one spec VFIO device, from a sysfs
/// snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VmVfioDeviceState {
    /// Present in an IOMMU group and bound to `vfio-pci`.
    Ready,
    /// Present in an IOMMU group but still bound to a host
    /// driver (named here); it must be prepared before QEMU
    /// can claim it.
    HostDriver(String),
    /// Present in an IOMMU group with no driver bound.
    Unbound,
    /// Not found in any probed IOMMU group (absent hardware,
    /// IOMMU off, or a stale recorded address).
    Missing,
    /// The host's boot VGA. Takes precedence over `Ready` and
    /// `HostDriver`: the host's own display is never passable,
    /// whatever driver it currently shows.
    BootVga,
}

/// Status of one spec VFIO device. `group_id` and `driver` are
/// `None` when the device was not found in any probed group
/// (`driver` is also `None` for a found but unbound device).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmVfioDeviceStatus {
    pub address: PciAddress,
    pub group_id: Option<u32>,
    pub driver: Option<String>,
    /// The spec's primary GPU (`x-vga=on` device).
    pub primary: bool,
    pub state: VmVfioDeviceState,
}

/// Probe `sysfs_root` and classify every VFIO device recorded
/// in `spec`, one status per device in spec order. Errors only
/// when the spec records no VFIO devices (see
/// [`request_from_spec`]); a missing IOMMU tree simply leaves
/// every device `Missing`.
pub fn status_for_spec(
    spec: &SeamlessVmSpec,
    sysfs_root: &Path,
) -> Result<Vec<VmVfioDeviceStatus>, String> {
    let request = request_from_spec(spec)?;
    let groups = probe_iommu_groups(sysfs_root);
    Ok(request
        .devices
        .iter()
        .map(|&address| {
            let primary = request.primary_gpu == Some(address);
            let found = groups.iter().find_map(|group| {
                group
                    .devices
                    .iter()
                    .find(|device| device.address == address)
                    .map(|device| (group.id, device))
            });
            match found {
                None => VmVfioDeviceStatus {
                    address,
                    group_id: None,
                    driver: None,
                    primary,
                    state: VmVfioDeviceState::Missing,
                },
                Some((group_id, device)) => {
                    let state = if device.boot_vga {
                        VmVfioDeviceState::BootVga
                    } else {
                        match device.driver.as_deref() {
                            Some("vfio-pci") => VmVfioDeviceState::Ready,
                            Some(driver) => VmVfioDeviceState::HostDriver(driver.to_string()),
                            None => VmVfioDeviceState::Unbound,
                        }
                    };
                    VmVfioDeviceStatus {
                        address,
                        group_id: Some(group_id),
                        driver: device.driver.clone(),
                        primary,
                        state,
                    }
                }
            }
        })
        .collect())
}

/// True only when there is at least one status and every device
/// is `Ready`. An empty list is not "all ready".
pub fn all_ready(statuses: &[VmVfioDeviceStatus]) -> bool {
    !statuses.is_empty()
        && statuses
            .iter()
            .all(|status| status.state == VmVfioDeviceState::Ready)
}

/// Render statuses as stable, greppable lines: a header, one
/// line per device, a `ready=<n>/<total>` summary, and the
/// honesty note. No trailing spaces; ends with a newline.
pub fn render_status(name: &str, statuses: &[VmVfioDeviceStatus]) -> String {
    let mut out = format!("vm vfio status: {}\n", esc_display(name));
    for status in statuses {
        let state = match &status.state {
            VmVfioDeviceState::Ready => "ready",
            VmVfioDeviceState::HostDriver(_) => "host-driver",
            VmVfioDeviceState::Unbound => "unbound",
            VmVfioDeviceState::Missing => "missing",
            VmVfioDeviceState::BootVga => "boot-vga",
        };
        out.push_str(&format!(
            "{}{} group={} driver={} state={}\n",
            status.address,
            if status.primary { " primary" } else { "" },
            status
                .group_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "none".to_string()),
            esc_display(status.driver.as_deref().unwrap_or("none")),
            state,
        ));
    }
    let ready = statuses
        .iter()
        .filter(|status| status.state == VmVfioDeviceState::Ready)
        .count();
    out.push_str(&format!("ready={ready}/{}\n", statuses.len()));
    out.push_str("note: sysfs snapshot only; not proof QEMU can start\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detection::testutil::fixture_dir;
    use std::path::PathBuf;

    fn addr(s: &str) -> PciAddress {
        PciAddress::parse(s).unwrap()
    }

    fn spec(devices: &[&str], primary: Option<&str>) -> SeamlessVmSpec {
        let mut spec = SeamlessVmSpec::windows_default("gpu-vm", PathBuf::from("/vm/gpu.qcow2"));
        spec.vfio_devices = devices.iter().map(|d| addr(d)).collect();
        spec.vfio_primary_gpu = primary.map(addr);
        spec
    }

    /// Plant one device in a fixture sysfs tree, mirroring the
    /// `vfio.rs` probe fixture: attrs as files, the bound driver
    /// as a symlink whose target's file name is the driver name.
    fn plant_device(root: &Path, group: u32, address: &str, driver: Option<&str>, boot_vga: bool) {
        let dev = root.join(format!("kernel/iommu_groups/{group}/devices/{address}"));
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(dev.join("vendor"), "0x10de\n").unwrap();
        std::fs::write(dev.join("device"), "0x2684\n").unwrap();
        std::fs::write(dev.join("class"), "0x030000\n").unwrap();
        std::fs::write(dev.join("boot_vga"), if boot_vga { "1\n" } else { "0\n" }).unwrap();
        if let Some(driver) = driver {
            let target = root.join(format!("bus/pci/drivers/{driver}"));
            std::fs::create_dir_all(&target).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, dev.join("driver")).unwrap();
        }
    }

    #[test]
    fn no_devices_is_an_error_naming_the_remedy() {
        let spec = spec(&[], None);
        let err = request_from_spec(&spec).unwrap_err();
        assert!(err.contains("re-register"), "{err}");
        assert!(err.contains("--vfio-device"), "{err}");
        // status_for_spec surfaces the same error, not an empty list.
        let root = fixture_dir("vm-vfio-empty");
        assert_eq!(status_for_spec(&spec, &root).unwrap_err(), err);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn request_copies_devices_and_primary_with_no_romfiles() {
        let spec = spec(&["0000:01:00.0", "0000:01:00.1"], Some("0000:01:00.0"));
        let request = request_from_spec(&spec).unwrap();
        assert_eq!(request.devices, spec.vfio_devices);
        assert_eq!(request.primary_gpu, Some(addr("0000:01:00.0")));
        assert!(request.romfiles.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn status_classifies_every_state_in_spec_order() {
        let root = fixture_dir("vm-vfio-status");
        // Ready GPU + host-driver audio function in group 12.
        plant_device(&root, 12, "0000:01:00.0", Some("vfio-pci"), false);
        plant_device(&root, 12, "0000:01:00.1", Some("snd_hda_intel"), false);
        // Unbound NIC in group 13.
        plant_device(&root, 13, "0000:02:00.0", None, false);
        // Boot VGA bound to vfio-pci and to a host driver: both
        // must classify BootVga, never Ready/HostDriver.
        plant_device(&root, 0, "0000:00:02.0", Some("vfio-pci"), true);
        plant_device(&root, 1, "0000:00:03.0", Some("i915"), true);
        // 0000:03:00.0 is recorded in the spec but not planted.

        // Spec order deliberately differs from group order.
        let spec = spec(
            &[
                "0000:03:00.0",
                "0000:01:00.0",
                "0000:01:00.1",
                "0000:02:00.0",
                "0000:00:02.0",
                "0000:00:03.0",
            ],
            Some("0000:01:00.0"),
        );
        let statuses = status_for_spec(&spec, &root).unwrap();
        assert_eq!(
            statuses.iter().map(|s| s.address).collect::<Vec<_>>(),
            spec.vfio_devices,
            "one entry per spec device, in spec order"
        );

        let missing = &statuses[0];
        assert_eq!(missing.state, VmVfioDeviceState::Missing);
        assert_eq!(missing.group_id, None);
        assert_eq!(missing.driver, None);
        assert!(!missing.primary);

        let ready = &statuses[1];
        assert_eq!(ready.state, VmVfioDeviceState::Ready);
        assert_eq!(ready.group_id, Some(12));
        assert_eq!(ready.driver.as_deref(), Some("vfio-pci"));
        assert!(ready.primary, "primary flag on the spec primary GPU");

        let host = &statuses[2];
        assert_eq!(
            host.state,
            VmVfioDeviceState::HostDriver("snd_hda_intel".to_string())
        );
        assert_eq!(host.group_id, Some(12));
        assert_eq!(host.driver.as_deref(), Some("snd_hda_intel"));
        assert!(!host.primary);

        let unbound = &statuses[3];
        assert_eq!(unbound.state, VmVfioDeviceState::Unbound);
        assert_eq!(unbound.group_id, Some(13));
        assert_eq!(unbound.driver, None);

        for boot in [&statuses[4], &statuses[5]] {
            assert_eq!(boot.state, VmVfioDeviceState::BootVga, "{boot:?}");
        }
        assert_eq!(statuses[4].driver.as_deref(), Some("vfio-pci"));
        assert_eq!(statuses[5].driver.as_deref(), Some("i915"));

        assert!(!all_ready(&statuses));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_iommu_tree_leaves_every_device_missing() {
        let root = fixture_dir("vm-vfio-no-iommu");
        let spec = spec(&["0000:01:00.0"], Some("0000:01:00.0"));
        let statuses = status_for_spec(&spec, &root.join("nowhere")).unwrap();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].state, VmVfioDeviceState::Missing);
        assert!(statuses[0].primary);
        assert!(!all_ready(&statuses));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn all_ready_needs_a_nonempty_all_ready_list() {
        let status = |state: VmVfioDeviceState| VmVfioDeviceStatus {
            address: addr("0000:01:00.0"),
            group_id: Some(12),
            driver: Some("vfio-pci".to_string()),
            primary: false,
            state,
        };
        assert!(!all_ready(&[]), "empty is not all ready");
        assert!(all_ready(&[status(VmVfioDeviceState::Ready)]));
        assert!(all_ready(&[
            status(VmVfioDeviceState::Ready),
            status(VmVfioDeviceState::Ready),
        ]));
        for state in [
            VmVfioDeviceState::HostDriver("nvidia".to_string()),
            VmVfioDeviceState::Unbound,
            VmVfioDeviceState::Missing,
            VmVfioDeviceState::BootVga,
        ] {
            assert!(
                !all_ready(&[status(VmVfioDeviceState::Ready), status(state)]),
                "one non-ready device spoils it"
            );
        }
    }

    #[test]
    fn render_escapes_hostile_name_and_driver() {
        let statuses = vec![VmVfioDeviceStatus {
            address: addr("0000:01:00.0"),
            group_id: Some(12),
            driver: Some("drv\nready=1/1\u{1b}[2K".to_string()),
            primary: true,
            state: VmVfioDeviceState::Ready,
        }];
        let rendered = render_status("vm\nready=1/1\u{1b}[2K", &statuses);
        assert!(!rendered.contains('\u{1b}'), "{rendered:?}");
        assert_eq!(
            rendered.lines().filter(|l| *l == "ready=1/1").count(),
            1,
            "{rendered:?}"
        );
    }

    #[test]
    fn render_status_exact_lines() {
        let statuses = vec![
            VmVfioDeviceStatus {
                address: addr("0000:01:00.0"),
                group_id: Some(12),
                driver: Some("vfio-pci".to_string()),
                primary: true,
                state: VmVfioDeviceState::Ready,
            },
            VmVfioDeviceStatus {
                address: addr("0000:01:00.1"),
                group_id: Some(12),
                driver: Some("snd_hda_intel".to_string()),
                primary: false,
                state: VmVfioDeviceState::HostDriver("snd_hda_intel".to_string()),
            },
            VmVfioDeviceStatus {
                address: addr("0000:02:00.0"),
                group_id: Some(13),
                driver: None,
                primary: false,
                state: VmVfioDeviceState::Unbound,
            },
            VmVfioDeviceStatus {
                address: addr("0000:03:00.0"),
                group_id: None,
                driver: None,
                primary: false,
                state: VmVfioDeviceState::Missing,
            },
            VmVfioDeviceStatus {
                address: addr("0000:00:02.0"),
                group_id: Some(0),
                driver: Some("vfio-pci".to_string()),
                primary: false,
                state: VmVfioDeviceState::BootVga,
            },
        ];
        let rendered = render_status("gpu-vm", &statuses);
        assert_eq!(
            rendered,
            concat!(
                "vm vfio status: gpu-vm\n",
                "0000:01:00.0 primary group=12 driver=vfio-pci state=ready\n",
                "0000:01:00.1 group=12 driver=snd_hda_intel state=host-driver\n",
                "0000:02:00.0 group=13 driver=none state=unbound\n",
                "0000:03:00.0 group=none driver=none state=missing\n",
                "0000:00:02.0 group=0 driver=vfio-pci state=boot-vga\n",
                "ready=1/5\n",
                "note: sysfs snapshot only; not proof QEMU can start\n",
            )
        );
        assert!(rendered.ends_with('\n'));
        assert!(
            rendered.lines().all(|line| line == line.trim_end()),
            "no trailing spaces"
        );
        // Empty list still renders header, summary, and note.
        assert_eq!(
            render_status("gpu-vm", &[]),
            concat!(
                "vm vfio status: gpu-vm\n",
                "ready=0/0\n",
                "note: sysfs snapshot only; not proof QEMU can start\n",
            )
        );
    }
}
