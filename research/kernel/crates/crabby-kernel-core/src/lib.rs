//! Host-testable core logic for the Crabby kernel research prototype.
//!
//! Everything in this crate is `no_std`, allocation-free, and free of
//! inline asm / port I/O / raw-pointer dereferences of hardware, so it
//! compiles and unit-tests on the host (`cargo test`) while also being
//! linked into the UEFI image (`crabby-boot-uefi`). The split is the
//! point: logic that *can* be tested without booting *is* tested
//! without booting; the thin hardware-touching shell lives in the boot
//! crate and is only verified by actually booting (QEMU/OVMF smoke
//! script, see `../../scripts/qemu-smoke.sh`).
//!
//! Honest scope: this is a research prototype, not a kernel. There is
//! no scheduler, no paging of our own, no IDT/GDT, no userspace, no
//! syscall surface. See `../../README.md` for the status matrix.

#![no_std]
#![forbid(unsafe_code)]

pub mod acpi;
pub mod bootinfo;
pub mod console;
pub mod driver;
pub mod log;
pub mod memmap;
pub mod pci;
