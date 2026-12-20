# Driver model design (kernel research prototype)

**Status: design + registry model implemented and host-tested;
serial/GOP operate hardware; PCI enumeration runs at boot and
virtio-blk/net + NVMe are probe-only (identified, registers read
and decoded, never operated); everything else is design-only.**
This document is the design record; the code that pins the model
down is `crates/crabby-kernel-core/src/driver.rs` (registry,
matching, capabilities), `src/pci.rs` (decode, enumeration,
capability walk, virtio/NVMe probe decode), and the shell in
`crates/crabby-boot-uefi/src/uefi/pci_hw.rs` (CF8/CFC + ECAM
access, probe). If this doc and the code disagree, the code's
tests are the truth and this doc is the bug.

## Principles

1. **Deny-by-default capabilities.** A driver declares what it
   requires (`MMIO`, `PORT_IO`, `IRQ`, `DMA`, `FIRMWARE`, `POWER`);
   policy grants a set; binding happens only if every required
   capability is granted. A denied binding is recorded as denied
   with the missing set, never silently bound and never silently
   dropped. This mirrors the agent semantic API's posture
   (deny-by-default, host-owned grants, audit) — the same rule at
   ring 0. Concrete example, already tested: the NVMe descriptor
   requires `MMIO|IRQ|DMA`; under a pre-IOMMU policy granting only
   `MMIO|IRQ` it is denied with `missing = DMA`, and binds only
   after IOMMU bring-up lets policy grant `DMA`.
2. **No DMA without an IOMMU domain.** DMA-capable drivers are not
   bound until VT-d/AMD-Vi (ACPI DMAR/IVRS) is configured, or the
   device is explicitly allowlisted for a bounce-buffer path. A
   buggy or malicious device must not be able to write kernel
   memory; this is the single most important driver-safety rule
   and it is enforced by the capability gate above, not by
   convention.
3. **Matching is scored, not first-come.** Exact vendor/device >
   class+subclass+prog-if > class+subclass > class. A generic
   class driver (e.g. xHCI by class) and a vendor-specific quirk
   driver can coexist; the specific one wins deterministically.
4. **Fixed-capacity, allocation-free registry.** Early boot
   registers console/serial drivers before a heap exists. Tables
   are const-sized arrays; overflow is an error, not a realloc.
5. **Honest stage labels.** Every descriptor carries
   `DesignOnly | ProbeOnly | Prototype`. Boot logs and docs must
   never report a design-only driver as hardware support. The
   registry enforces this in the result type: a best match whose
   stage is `DesignOnly` returns `BindingState::DesignOnly` even
   if policy grants every capability it declares. Registering the
   same PCI address, or the same named ACPI/platform device on the
   same bus, twice is also rejected so one physical device cannot
   be double-bound or double-probed.
6. **Kernel vs. userspace drivers.** Ring-0 drivers are limited to
   what boot, storage, input, and display strictly need. Anything
   that can live behind a capability-checked IPC boundary
   (printers, scanners, exotic USB classes, filesystems beyond the
   root) should, once userspace + IOMMU exist: a crashed userspace
   driver restarts; a crashed ring-0 driver is a panic. This is a
   direction, not a current capability — ring-3 processes exist
   (`USERSPACE.md`) but there is no IPC boundary or IOMMU yet, so
   no driver runs in userspace.

## Buses and enumeration (planned order)

| Bus | Enumeration source | State |
|---|---|---|
| Platform | Known by construction (COM1, GOP, PS/2) | Serial + GOP bound by construction today; registry entries exist |
| PCI/PCIe | ECAM from ACPI MCFG; legacy 0xCF8/0xCFC fallback | **Implemented + QEMU-verified**: bridge recursion, multi-function, BAR sizing (restored), capability walk; devices registered + bound under probe policy |
| ACPI | DSDT/SSDT namespace walk (`_HID`/`_CID`, `_CRS`, `_PRT`) | RSDP discovery done; **AML interpreter not implemented** (see below) |
| USB | xHCI root hub → device tree | Design only |
| Virtio | PCI transport (modern) | **Probe-only**: vendor-cap walk, common-config features/queues/status read (virtio 1.x confirmed under QEMU); no virtqueues, DRIVER_OK never set |

## The AML problem, stated plainly

Real hardware needs ACPI AML interpretation for power management,
PCI IRQ routing on some systems, embedded controllers, battery,
thermal, and suspend. Writing an AML interpreter is a project in
itself (months, specialist work, endless firmware quirks); porting
an existing one (e.g. ACPICA, or a Rust AML crate if one passes the
dependency audit) is the realistic path, and each option has
license/dependency-policy implications that need an explicit
decision. Until then: QEMU and well-behaved desktops work without
AML for basic bring-up; laptops, suspend, and battery do not.
This prototype does not pretend otherwise.

## Per-driver roadmap

Difficulty is for a small team, honest scale: D1 days–weeks,
D2 weeks–months, D3 months–a year, D4 1–3+ years/specialists,
D5 multi-year or third-party-blocked.

| Driver | Stage today | Needs first | Difficulty | Notes |
|---|---|---|---|---|
| serial-16550 | **Prototype** (COM1, polled) | — | D1 | IRQ-driven RX later; MMIO UARTs for ARM64 much later |
| gop-framebuffer | **Prototype** (console) | — | D1 | No mode setting, no acceleration; flicker-free handoff = keep firmware mode |
| ps2-keyboard/mouse | Prototype (keyboard IRQ decode; registry stage Prototype) | mouse, LED/layouts | D1 | First real interrupt consumer; trivial protocol |
| PCI enumeration + ECAM | **Implemented (probe rung)** | — | D2 | ECAM via MCFG + CF8 fallback, BAR sizing; BAR *assignment* for unconfigured devices still not done (firmware pre-assigns on q35); MSI/MSI-X decode/encode model in core, not enabled on devices |
| virtio-blk / virtio-net | **ProbeOnly** | DMA/IOMMU policy, IRQ (MSI-X), virtqueue + heap/sched (subsets landed) | D2 | Best first storage/net drivers: spec'd, QEMU-native, no firmware blobs. Probe reads features (VERSION_1 set, queues counted); operating needs DMA grant |
| NVMe | **ProbeOnly** | MSI-X, DMA, admin queue | D2–D3 | Probe reads/decodes CAP/VS/CC/CSTS from BAR0 (QEMU: v1.4, MQES 2047, ready); controller not enabled by us. Clean spec; queue pairs + PRP/SGL next |
| AHCI/SATA | DesignOnly | PCI enum, DMA | D2 | Legacy but ubiquitous; FIS/command-list model |
| xHCI (USB host) | DesignOnly | PCI enum, MSI, DMA, timers | D3 | TRB rings, device contexts; then HID class driver for keyboards |
| USB HID | DesignOnly | xHCI | D2 | Boot protocol first |
| e1000/e1000e, rtl8139 | DesignOnly | PCI enum, DMA | D2 | QEMU staples; real NIC diversity is the long tail |
| Intel/AMD GPU (accel) | Not started | Everything above + firmware blobs | D4–D5 | Closed firmware, huge command-processor surface; GOP framebuffer is the honest ceiling for a long time |
| WiFi | Not started | USB/PCIe, firmware blobs, cfg80211-equivalent stack | D4–D5 | Closed firmware + regulatory + supplicant; hardest common driver |
| Audio (HDA) | Not started | PCI enum, DMA | D3 | Codec graph walking is the fiddly part |
| ACPI AML / power (S3/S0ix) | Not started | AML decision (above) | D4 | Modern standby increasingly mandatory on laptops |
| TPM 2.0 (measured boot) | Not started | CRB/MMIO or SPI | D2–D3 | Needed for sealed disk keys / attestation story |
| Windows .sys / Linux .ko compat | **Never (by design)** | — | D5 | VM passthrough or dual-boot is the honest answer; see dual-personality research |

## Probe policy (implemented)

Enumeration runs in stage 1 under the firmware identity map
(BAR/ECAM windows are firmware-mapped uncacheable; our own
identity map is cached RW, so device MMIO after the CR3 switch
needs UC page splits first — that mapping rung gates operating
drivers, not just DMA policy). Binding policy at probe time
grants `MMIO|PORT_IO` only: virtio/NVMe match their descriptors
and are recorded **Denied** (missing IRQ+DMA), which is the
correct outcome until IOMMU + MSI-X land. A design-only best
match is counted separately as `design_only`, not as bound or
unmatched — unless a lower-scoring driver can actually bind
under current policy, in which case the bindable driver wins
instead of being shadowed. Probing itself never enables bus-master, never sets
virtio DRIVER_OK, and never enables the NVMe controller; the only
writes are BAR-size probes (restored), virtio feature-bank
selects, and memory-decode enable where firmware left it off
(logged). BAR sizing clears IO/memory decode **and bus-master**
before all-ones writes and restores the original command after.
Memory-decode enable clears bus-master and writes a zero PCI
status half: status bits are write-1-to-clear, so writing back
the status just read would silently clear pending error bits.
Probe register windows must be fully inside a sized memory BAR
(`pci::bar_window`); IO BARs, unsized BARs, wrapping windows, and
duplicate virtio common/notify capabilities are refused rather
than dereferenced or resolved last-wins. This does not quiesce a
device firmware already left DMA-active before enumeration, and
it is not an IOMMU/DMA-safety claim.

QEMU evidence (2026-12-16, q35, virtio-blk + virtio-net + NVMe
attached): ECAM window from MCFG at 0xE0000000, 8 devices,
virtio caps [PCI, notify, device, ISR, common] on BAR4,
features VERSION_1, NVMe BAR0 16 KiB at 0xC000008000, CAP
MQES=2047, VS 1.4.0, CSTS ready. Markers
`CRABBY-KERNEL-PCI-OK` / `-VIRTIO-PROBE-OK` / `-NVME-PROBE-OK`
gate the smoke script.

## Interrupt and DMA model (design)

- **Interrupts**: MSI/MSI-X preferred for PCI devices (no sharing,
  no _PRT dependency); IOAPIC lines for platform devices (PS/2,
  RTC, ACPI SCI). Driver IRQ handlers run in interrupt context
  with a strict budget and defer work to a workqueue equivalent;
  no allocation, no blocking, no capability grants from IRQ
  context.
- **DMA**: coherent vs. streaming mappings distinguished in the API
  from day one (retrofitting this distinction is miserable);
  every mapping goes through the device's IOMMU domain; bounce
  buffers only as an explicit, logged fallback.
- **Power**: drivers declare wakeup capability (`POWER`); runtime
  PM (autosuspend) is opt-in per driver, never assumed. Suspend
  ordering is reverse-probe order; resume failure of a storage
  driver is fatal and reported, not papered over.
- **Hotplug**: bus rescan + registry bind/unbind events; unbind
  must quiesce DMA and mask interrupts before the device is
  released. (Design only; no hotplug exists yet.)
- **Signing**: once drivers load as separate modules (not yet),
  module signing chains from the Secure Boot root; unsigned
  modules are refused by default, with a developer-mode override
  that taints the boot log visibly.

## What "done" means for a driver here

A driver leaves `DesignOnly` only when: it binds through the
registry under the capability policy, operates the device under
QEMU (or named real hardware) in the smoke path, handles device
absence/failure without hanging boot, and its stage label and this
table are updated in the same change. Probe-only identification
does not count as support and is labeled `ProbeOnly`.
