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
//! Honest scope: this is a research prototype, not a kernel.
//! Userspace is a subset (static ELF64, `int 0x80` syscalls,
//! timer preemption between ring-3 processes — see
//! `../../docs/USERSPACE.md`); the scheduler and heap are subsets
//! (see `../../docs/SCHED_HEAP.md`), and PCI drivers probe but do
//! not operate devices yet. See `../../README.md`.

#![no_std]
#![forbid(unsafe_code)]

pub mod acpi;
pub mod apic;
pub mod bootinfo;
pub mod console;
pub mod driver;
pub mod elf;
pub mod frame_alloc;
pub mod heap;
pub mod log;
pub mod memmap;
pub mod paging;
pub mod pci;
pub mod personality;
pub mod process;
pub mod ps2;
pub mod sched;
pub mod x86;
