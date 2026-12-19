//! Crabby kernel research prototype: UEFI bootloader + kernel hello
//! as one unified image (`BOOTX64.EFI`).
//!
//! Boot sequence implemented here:
//!   1. Serial (COM1) + QEMU debugcon logging up first, before
//!      anything that can fail silently.
//!   2. Hello via UEFI ConOut; watchdog timer disabled.
//!   3. GOP located; framebuffer geometry captured (BltOnly / no GOP
//!      degrades to serial-only, it does not abort the boot).
//!   4. ACPI RSDP located in the UEFI configuration table.
//!   5. Memory map fetched and `ExitBootServices` called with the
//!      standard retry loop (the map key invalidates on any
//!      allocation, so no allocations happen inside the loop).
//!   6. `kernel_main` (stage 1, firmware stack): validates BootInfo,
//!      sanitizes the memory map, discovers the ACPI MADT, builds
//!      our own page tables (identity map + high guarded stacks +
//!      uncacheable APIC/IOAPIC pages), loads our own GDT/TSS/IDT,
//!      and switches to our own stack.
//!   7. PCI enumeration (ECAM via MCFG, CF8/CFC fallback) with
//!      BAR sizing, registry binding under probe policy, and
//!      virtio/NVMe register probes — still in stage 1, under the
//!      firmware identity map (see pci_hw for why).
//!   8. `kernel_stage2` (own stack): exception self-tests (int3,
//!      guard-page fault), legacy PIC masked, LAPIC timer calibrated
//!      against the PIT and running periodic, PS/2 keyboard on IRQ1
//!      via the IOAPIC, interrupts enabled; heap arena self-test;
//!      cooperative kernel tasks (real context switches, heap
//!      stacks, sleep/yield) run to completion; waits for timer
//!      ticks plus a decoded key press, draws the summary to the
//!      framebuffer console, prints the smoke-test markers, halts.
//!
//! Honest limits (see ../../README.md for the full matrix): BSP
//! only, kernel not preemptible (ring-3 processes are), heap
//! subset (no GlobalAlloc, no locking), userspace subset (static
//! ELF, int 0x80, no fork/signals/IPC/FS), identity map is RW
//! supervisor (user pages W^X), PCI drivers probe but do not
//! operate devices (no DMA/IRQ policy grant yet). We own the CPU
//! state, can see the bus, and run isolated processes now; we are
//! still not an operating system.
//!
//! UEFI bindings are hand-written raw structs (zero external
//! dependencies, per the product dependency policy). The layouts
//! below follow the UEFI spec (System Table, Boot Services, GOP);
//! they are exercised by the QEMU/OVMF smoke script, which is the
//! only honest way to verify ABI structs like these.

#![cfg_attr(target_os = "uefi", no_std)]
#![cfg_attr(target_os = "uefi", no_main)]

#[cfg(not(target_os = "uefi"))]
fn main() {
    // Reference the core crate so host builds don't warn about an
    // unused dependency; the real consumer is the UEFI build below.
    let _ = crabby_kernel_core::bootinfo::BOOT_INFO_MAGIC;
    eprintln!(
        "crabby-boot-uefi only builds for x86_64-unknown-uefi.\n\
         Build:  cargo build --release -p crabby-boot-uefi --target x86_64-unknown-uefi\n\
         Smoke:  ../../scripts/qemu-smoke.sh"
    );
    std::process::exit(2);
}

#[cfg(target_os = "uefi")]
mod uefi {
    mod apic_hw;
    mod cpu;
    mod heap_hw;
    mod pci_hw;
    mod ps2_hw;
    mod sched_hw;
    mod user_hw;

    use core::ffi::c_void;
    use core::fmt::Write as _;
    use crabby_kernel_core::bootinfo::{BootInfo, FramebufferInfo};
    use crabby_kernel_core::console::{FramebufferConsole, PixelFormat};
    use crabby_kernel_core::log::RingLog;
    use crabby_kernel_core::memmap::{
        decode_uefi_memory_map, sanitize, usable_bytes, FrameAllocator, MemoryKind, MemoryRegion,
    };

    pub type EfiStatus = usize;
    pub const EFI_SUCCESS: EfiStatus = 0;

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub struct EfiGuid {
        pub data1: u32,
        pub data2: u16,
        pub data3: u16,
        pub data4: [u8; 8],
    }

    pub const GOP_GUID: EfiGuid = EfiGuid {
        data1: 0x9042_a9de,
        data2: 0x23dc,
        data3: 0x4a38,
        data4: [0x96, 0xfb, 0x7a, 0xde, 0xd0, 0x80, 0x51, 0x6a],
    };
    pub const ACPI_20_GUID: EfiGuid = EfiGuid {
        data1: 0x8868_e871,
        data2: 0xe4f1,
        data3: 0x11d3,
        data4: [0xbc, 0x22, 0x00, 0x80, 0xc7, 0x32, 0x49, 0xc8],
    };
    pub const ACPI_10_GUID: EfiGuid = EfiGuid {
        data1: 0xeb9d_2d30,
        data2: 0x2d88,
        data3: 0x11d3,
        data4: [0x9a, 0x16, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d],
    };

    #[repr(C)]
    pub struct EfiTableHeader {
        pub signature: u64,
        pub revision: u32,
        pub header_size: u32,
        pub crc32: u32,
        pub reserved: u32,
    }

    #[repr(C)]
    pub struct SimpleTextOutput {
        pub reset: usize,
        pub output_string:
            unsafe extern "efiapi" fn(*mut SimpleTextOutput, *const u16) -> EfiStatus,
        // Remaining fields (TestString, QueryMode, ...) unused.
    }

    type GetMemoryMapFn = unsafe extern "efiapi" fn(
        *mut usize,
        *mut u8,
        *mut usize,
        *mut usize,
        *mut u32,
    ) -> EfiStatus;
    type AllocatePoolFn = unsafe extern "efiapi" fn(usize, usize, *mut *mut c_void) -> EfiStatus;
    type ExitBootServicesFn = unsafe extern "efiapi" fn(*mut c_void, usize) -> EfiStatus;
    type LocateProtocolFn =
        unsafe extern "efiapi" fn(*const EfiGuid, *mut c_void, *mut *mut c_void) -> EfiStatus;
    type SetWatchdogTimerFn = unsafe extern "efiapi" fn(u64, u64, usize, *mut u16) -> EfiStatus;

    /// UEFI Boot Services table. Field order is the spec order;
    /// unused entries are `usize` placeholders so offsets stay right.
    /// Getting this order wrong is the classic hand-written-UEFI bug,
    /// which is why the QEMU smoke test is a hard gate, not a nicety.
    #[repr(C)]
    pub struct BootServices {
        pub hdr: EfiTableHeader,
        pub raise_tpl: usize,                       // 0
        pub restore_tpl: usize,                     // 1
        pub allocate_pages: usize,                  // 2
        pub free_pages: usize,                      // 3
        pub get_memory_map: GetMemoryMapFn,         // 4
        pub allocate_pool: AllocatePoolFn,          // 5
        pub free_pool: usize,                       // 6
        pub create_event: usize,                    // 7
        pub set_timer: usize,                       // 8
        pub wait_for_event: usize,                  // 9
        pub signal_event: usize,                    // 10
        pub close_event: usize,                     // 11
        pub check_event: usize,                     // 12
        pub install_protocol_interface: usize,      // 13
        pub reinstall_protocol_interface: usize,    // 14
        pub uninstall_protocol_interface: usize,    // 15
        pub handle_protocol: usize,                 // 16
        pub reserved: usize,                        // 17
        pub register_protocol_notify: usize,        // 18
        pub locate_handle: usize,                   // 19
        pub locate_device_path: usize,              // 20
        pub install_configuration_table: usize,     // 21
        pub load_image: usize,                      // 22
        pub start_image: usize,                     // 23
        pub exit: usize,                            // 24
        pub unload_image: usize,                    // 25
        pub exit_boot_services: ExitBootServicesFn, // 26
        pub get_next_monotonic_count: usize,        // 27
        pub stall: usize,                           // 28
        pub set_watchdog_timer: SetWatchdogTimerFn, // 29
        pub connect_controller: usize,              // 30
        pub disconnect_controller: usize,           // 31
        pub open_protocol: usize,                   // 32
        pub close_protocol: usize,                  // 33
        pub open_protocol_information: usize,       // 34
        pub protocols_per_handle: usize,            // 35
        pub locate_handle_buffer: usize,            // 36
        pub locate_protocol: LocateProtocolFn,      // 37
                                                    // InstallMultiple/UninstallMultiple/CalculateCrc32/CopyMem/
                                                    // SetMem/CreateEventEx follow; unused, omitted.
    }

    #[repr(C)]
    pub struct ConfigTable {
        pub guid: EfiGuid,
        pub vendor_table: *mut c_void,
    }

    #[repr(C)]
    pub struct SystemTable {
        pub hdr: EfiTableHeader,
        pub firmware_vendor: *const u16,
        pub firmware_revision: u32,
        pub console_in_handle: *mut c_void,
        pub con_in: *mut c_void,
        pub console_out_handle: *mut c_void,
        pub con_out: *mut SimpleTextOutput,
        pub standard_error_handle: *mut c_void,
        pub std_err: *mut SimpleTextOutput,
        pub runtime_services: *mut c_void,
        pub boot_services: *mut BootServices,
        pub number_of_table_entries: usize,
        pub configuration_table: *mut ConfigTable,
    }

    #[repr(C)]
    pub struct GopModeInfo {
        pub version: u32,
        pub horizontal_resolution: u32,
        pub vertical_resolution: u32,
        pub pixel_format: u32,
        pub pixel_information: [u32; 4],
        pub pixels_per_scan_line: u32,
    }

    #[repr(C)]
    pub struct GopMode {
        pub max_mode: u32,
        pub mode: u32,
        pub info: *mut GopModeInfo,
        pub size_of_info: usize,
        pub frame_buffer_base: u64,
        pub frame_buffer_size: usize,
    }

    #[repr(C)]
    pub struct GraphicsOutput {
        pub query_mode: usize,
        pub set_mode: usize,
        pub blt: usize,
        pub mode: *mut GopMode,
    }

    // ---- port I/O (COM1 serial + QEMU debugcon) ----

    #[inline]
    unsafe fn outb(port: u16, value: u8) {
        core::arch::asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack));
    }
    #[inline]
    unsafe fn inb(port: u16) -> u8 {
        let value: u8;
        core::arch::asm!("in al, dx", out("al") value, in("dx") port, options(nomem, nostack));
        value
    }

    const COM1: u16 = 0x3F8;
    const DEBUGCON: u16 = 0xE9;

    pub struct Serial;

    impl Serial {
        pub fn init() {
            unsafe {
                outb(COM1 + 1, 0x00); // disable interrupts
                outb(COM1 + 3, 0x80); // DLAB on
                outb(COM1, 0x01); // divisor 1 = 115200 baud
                outb(COM1 + 1, 0x00);
                outb(COM1 + 3, 0x03); // 8 bits, no parity, 1 stop
                outb(COM1 + 2, 0xC7); // FIFO on, clear, 14-byte threshold
                outb(COM1 + 4, 0x0B); // DTR/RTS/OUT2
            }
        }

        pub fn write_byte(&self, b: u8) {
            unsafe {
                // Bounded wait for transmit-empty: if no UART is
                // present we must not hang the boot on logging.
                let mut spins = 0u32;
                while inb(COM1 + 5) & 0x20 == 0 && spins < 100_000 {
                    spins += 1;
                    core::hint::spin_loop();
                }
                outb(COM1, b);
                outb(DEBUGCON, b);
            }
        }
    }

    impl core::fmt::Write for Serial {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            for &b in s.as_bytes() {
                if b == b'\n' {
                    self.write_byte(b'\r');
                }
                self.write_byte(b);
            }
            Ok(())
        }
    }

    pub fn halt_forever() -> ! {
        loop {
            unsafe {
                core::arch::asm!("hlt", options(nomem, nostack));
            }
        }
    }

    // Large early-boot buffers live in BSS, not on the firmware stack.
    // 256 KiB map buffer / 40-byte descriptors = at most 6553.
    static mut REGIONS: [MemoryRegion; 6656] = [MemoryRegion {
        start: 0,
        len: 0,
        kind: MemoryKind::Reserved,
    }; 6656];
    static mut BOOT_LOG: RingLog<4096> = RingLog::new();

    fn con_out_print(st: *mut SystemTable, msg: &[u16]) {
        if st.is_null() {
            return;
        }
        unsafe {
            let con_out = (*st).con_out;
            if !con_out.is_null() && (*con_out).output_string as usize != 0 {
                let _ = ((*con_out).output_string)(con_out, msg.as_ptr());
            }
        }
    }

    macro_rules! utf16 {
        ($s:literal) => {{
            // Compile-time UTF-16 for ASCII literals, NUL-terminated.
            const BYTES: &[u8] = $s.as_bytes();
            const fn build() -> [u16; BYTES.len() + 1] {
                let mut out = [0u16; BYTES.len() + 1];
                let mut i = 0;
                while i < BYTES.len() {
                    out[i] = BYTES[i] as u16;
                    i += 1;
                }
                out
            }
            build()
        }};
    }

    #[no_mangle]
    pub extern "efiapi" fn efi_main(
        image_handle: *mut c_void,
        system_table: *mut SystemTable,
    ) -> EfiStatus {
        Serial::init();
        let mut serial = Serial;
        // Firmware guarantees a system table, but every field below
        // is dereferenced through it; fail on serial (already up)
        // rather than faulting on a null table.
        if system_table.is_null() {
            let _ = writeln!(serial, "FATAL: null system table");
            return 0x8000_0000_0000_0005;
        }
        let _ = writeln!(serial, "CRABBY-BOOT-STAGE1 serial up");
        let _ = writeln!(
            serial,
            "Crabby kernel research prototype (UEFI boot, own GDT/IDT/paging/stack, APIC+PS2 IRQ)"
        );
        let boot_services = unsafe { (*system_table).boot_services };
        if boot_services.is_null() {
            let _ = writeln!(serial, "FATAL: no boot services table");
            return 0x8000_0000_0000_0001;
        }
        // Table signatures ("IBI SYST" / "BOOTSERV") and the
        // function pointers we call: a null/garbled table must
        // fail on serial, not jump through a null pointer.
        const ST_SIG: u64 = 0x5453_5953_2049_4249;
        const BS_SIG: u64 = 0x5652_4553_544f_4f42;
        let tables_ok = unsafe {
            (*system_table).hdr.signature == ST_SIG
                && (*boot_services).hdr.signature == BS_SIG
                && (*boot_services).get_memory_map as usize != 0
                && (*boot_services).allocate_pool as usize != 0
                && (*boot_services).exit_boot_services as usize != 0
                && (*boot_services).locate_protocol as usize != 0
                && (*boot_services).set_watchdog_timer as usize != 0
        };
        if !tables_ok {
            let _ = writeln!(serial, "FATAL: bad system/boot services table");
            return 0x8000_0000_0000_0001;
        }
        con_out_print(
            system_table,
            &utf16!("Crabby kernel research prototype\r\n"),
        );

        // Disable the 5-minute firmware watchdog; we intend to halt
        // on screen, not get reset mid-inspection.
        let watchdog =
            unsafe { ((*boot_services).set_watchdog_timer)(0, 0, 0, core::ptr::null_mut()) };
        if watchdog != EFI_SUCCESS {
            let _ = writeln!(serial, "warn: watchdog disable failed: {:#x}", watchdog);
        }

        let mut boot_info = BootInfo::new();
        boot_info.runtime_services_addr = unsafe { (*system_table).runtime_services as u64 };

        // --- GOP framebuffer (optional; serial-only fallback) ---
        unsafe {
            let mut gop_ptr: *mut c_void = core::ptr::null_mut();
            let status =
                ((*boot_services).locate_protocol)(&GOP_GUID, core::ptr::null_mut(), &mut gop_ptr);
            if status == EFI_SUCCESS && !gop_ptr.is_null() {
                let gop = gop_ptr as *mut GraphicsOutput;
                let mode = (*gop).mode;
                if !mode.is_null()
                    && !(*mode).info.is_null()
                    && (*mode).size_of_info >= core::mem::size_of::<GopModeInfo>()
                    && (*mode).mode < (*mode).max_mode
                {
                    let info = &*(*mode).info;
                    if PixelFormat::from_gop(info.pixel_format).is_some() {
                        boot_info.framebuffer_present = 1;
                        boot_info.framebuffer = FramebufferInfo {
                            base: (*mode).frame_buffer_base,
                            size_bytes: (*mode).frame_buffer_size as u64,
                            width: info.horizontal_resolution,
                            height: info.vertical_resolution,
                            stride_pixels: info.pixels_per_scan_line,
                            pixel_format: info.pixel_format,
                        };
                        let _ = writeln!(
                            serial,
                            "CRABBY-BOOT-STAGE2 gop {}x{} stride {} format {}",
                            info.horizontal_resolution,
                            info.vertical_resolution,
                            info.pixels_per_scan_line,
                            info.pixel_format
                        );
                    } else {
                        let _ = writeln!(
                            serial,
                            "CRABBY-BOOT-STAGE2 gop present but pixel format {} unsupported (serial only)",
                            info.pixel_format
                        );
                    }
                }
            } else {
                let _ = writeln!(serial, "CRABBY-BOOT-STAGE2 no gop (serial only)");
            }
        }

        // --- ACPI RSDP from the configuration table ---
        unsafe {
            let count = (*system_table).number_of_table_entries;
            let tables = (*system_table).configuration_table;
            // Cap the walk: a forged entry count must not walk
            // off the table into arbitrary memory.
            let count = if tables.is_null() { 0 } else { count.min(1024) };
            for i in 0..count {
                let entry = &*tables.add(i);
                if entry.vendor_table.is_null() {
                    continue;
                }
                if entry.guid == ACPI_20_GUID || entry.guid == ACPI_10_GUID {
                    boot_info.rsdp_addr = entry.vendor_table as u64;
                    if entry.guid == ACPI_20_GUID {
                        break; // prefer 2.0; keep scanning past a 1.0 hit
                    }
                }
            }
            let _ = writeln!(serial, "acpi rsdp at {:#x}", boot_info.rsdp_addr);
        }

        // Sanitize optional pointers/geometry BEFORE
        // ExitBootServices: bad GOP geometry degrades to
        // serial-only, misaligned RSDP/runtime pointers are
        // dropped, instead of halting after exit.
        if boot_info.framebuffer_present != 0 {
            let fb = boot_info.framebuffer;
            let need = (fb.stride_pixels as u64)
                .checked_mul(fb.height as u64)
                .and_then(|n| n.checked_mul(4));
            let ok = fb.base != 0
                && fb.base % 4 == 0
                && fb.width > 0
                && fb.height > 0
                && fb.width <= 16384
                && fb.height <= 16384
                && fb.stride_pixels >= fb.width
                && fb.stride_pixels <= 32768
                && fb.size_bytes <= 1024 * 1024 * 1024
                && matches!(need, Some(n) if n <= fb.size_bytes)
                && fb.base.checked_add(fb.size_bytes).is_some();
            if !ok {
                let _ = writeln!(serial, "gop geometry invalid; serial only");
                boot_info.framebuffer_present = 0;
            }
        }
        if boot_info.rsdp_addr % 16 != 0 {
            boot_info.rsdp_addr = 0;
        }
        if boot_info.runtime_services_addr % 8 != 0 {
            boot_info.runtime_services_addr = 0;
        }

        // --- Memory map + ExitBootServices retry loop ---
        // Allocate the map buffer once, generously; allocating inside
        // the loop would invalidate the map key we are about to use.
        let mut map_capacity: usize = 64 * 1024;
        let mut map_buffer: *mut c_void = core::ptr::null_mut();
        let status = unsafe {
            // EfiLoaderData = 2: survives ExitBootServices, owned by us.
            ((*boot_services).allocate_pool)(2, map_capacity, &mut map_buffer)
        };
        if status != EFI_SUCCESS || map_buffer.is_null() {
            let _ = writeln!(serial, "FATAL: memory map buffer allocation failed");
            return 0x8000_0000_0000_0002;
        }

        let mut map_size = MAP_BUFFER_SIZE;
        let mut map_key: usize = 0;
        let mut desc_size: usize = 0;
        let mut desc_version: u32 = 0;
        let mut exited = false;
        for _attempt in 0..8 {
            map_size = map_capacity;
            let status = unsafe {
                ((*boot_services).get_memory_map)(
                    &mut map_size,
                    map_buffer as *mut u8,
                    &mut map_key,
                    &mut desc_size,
                    &mut desc_version,
                )
            };
            if status == 0x8000_0000_0000_0005 && map_capacity < 256 * 1024 {
                // BUFFER_TOO_SMALL: grow (map_size = needed) and retry.
                map_capacity = (map_size + 8192).min(256 * 1024);
                let alloc =
                    unsafe { ((*boot_services).allocate_pool)(2, map_capacity, &mut map_buffer) };
                if alloc != EFI_SUCCESS || map_buffer.is_null() {
                    let _ = writeln!(serial, "FATAL: map buffer grow failed");
                    return 0x8000_0000_0000_0002;
                }
                continue;
            }
            if status != EFI_SUCCESS {
                let _ = writeln!(serial, "FATAL: GetMemoryMap failed: {:#x}", status);
                return 0x8000_0000_0000_0003;
            }
            if map_size > map_capacity || desc_size < 40 || desc_size > 1024 || desc_version != 1 {
                let _ = writeln!(
                    serial,
                    "FATAL: GetMemoryMap shape map_size={} desc_size={}",
                    map_size, desc_size
                );
                return 0x8000_0000_0000_0003;
            }
            // No ConOut/serial-formatting allocations exist in our
            // code (no heap at all), and serial port writes do not
            // touch boot services, so logging here cannot invalidate
            // the map key. Keep it that way.
            let status = unsafe { ((*boot_services).exit_boot_services)(image_handle, map_key) };
            if status == EFI_SUCCESS {
                exited = true;
                break;
            }
            // Map changed under us; loop and fetch a fresh key.
        }
        if !exited {
            // Boot services are still active: we can still talk.
            let _ = writeln!(serial, "FATAL: ExitBootServices failed after retries");
            con_out_print(system_table, &utf16!("Crabby: ExitBootServices failed\r\n"));
            return 0x8000_0000_0000_0004;
        }

        // From here: no boot services, no ConOut. Serial + GOP only.
        boot_info.memory_map_addr = map_buffer as u64;
        boot_info.memory_map_size = map_size as u64;
        boot_info.memory_descriptor_size = desc_size as u64;
        boot_info.memory_descriptor_version = desc_version;

        kernel_main(&boot_info)
    }

    // ---- kernel stage 1 (firmware stack) -> stage 2 (own stack) ----

    #[derive(Clone, Copy)]
    struct Stage2State {
        boot_info: BootInfo,
        live_regions: usize,
        truncated_regions: usize,
        usable_mib: u64,
        first_frame: u64,
        pci: pci_hw::PciSummary,
        heap_base: u64,
        heap_len: usize,
        kernel_stack_phys: u64,
        df_stack_phys: u64,
        nmi_stack_phys: u64,
        user_pool_base: u64,
        user_pool_pages: u64,
        identity_gib: u64,
        tables_used: u64,
        frames_allocated: u64,
        cr3: u64,
        madt_found: bool,
        madt: crabby_kernel_core::apic::MadtInfo,
        fb_base: u64,
        fb_end: u64,
    }

    static mut STAGE2: Option<Stage2State> = None;

    fn kernel_main(boot_info: &BootInfo) -> ! {
        let mut serial = Serial;
        // Interrupts off until our IDT/APIC are ready; firmware
        // interrupt state is not ours to inherit.
        cpu::cli();
        let _ = writeln!(serial, "CRABBY-KERNEL-ENTRY exit-boot-services ok");

        if let Err(e) = boot_info.validate() {
            let _ = writeln!(serial, "FATAL: invalid boot info: {:?}", e);
            halt_forever();
        }

        // Decode the UEFI memory map into core regions.
        // All-or-nothing: a truncated/overflowing map fails the
        // boot instead of dropping reserved regions the frame
        // allocator would then hand out.
        let desc_size = boot_info.memory_descriptor_size as usize;
        let map_bytes = unsafe {
            core::slice::from_raw_parts(
                boot_info.memory_map_addr as *const u8,
                boot_info.memory_map_size as usize,
            )
        };
        let regions = unsafe { &mut *core::ptr::addr_of_mut!(REGIONS) };
        let region_count = match decode_uefi_memory_map(map_bytes, desc_size, regions) {
            Ok(n) => n,
            Err(e) => {
                let _ = writeln!(serial, "FATAL: memory map decode failed: {:?}", e);
                halt_forever();
            }
        };
        let truncated = 0usize;
        let live = match sanitize(&mut regions[..region_count]) {
            Ok(n) => n,
            Err(e) => {
                let _ = writeln!(serial, "FATAL: memory map sanitize failed: {:?}", e);
                halt_forever();
            }
        };
        let usable_mib = usable_bytes(&regions[..live]) / (1024 * 1024);
        // Identity-map sizing must cover RAM (and ACPI/runtime
        // regions we still read), not the reserved/MMIO holes the
        // firmware map reports up to 1 TiB on q35. The framebuffer
        // and sub-4-GiB MMIO window are accounted for separately.
        // Only ranges touched after the CR3 switch size the
        // identity map: runtime/ACPI-reclaimable regions are
        // read before it (firmware paging) or never.
        let ram_end = regions[..live]
            .iter()
            .filter(|r| {
                !matches!(
                    r.kind,
                    MemoryKind::Reserved
                        | MemoryKind::Mmio
                        | MemoryKind::ReservedRuntime
                        | MemoryKind::AcpiReclaimable
                )
            })
            .map(|r| r.end())
            .max()
            .unwrap_or(0);
        let mut frames = FrameAllocator::new(&regions[..live]);
        let first_frame = frames.allocate_frame().unwrap_or(0);

        // ACPI MADT discovery (while firmware identity paging is
        // still active; our identity map preserves these addresses).
        let (madt, madt_found) = match apic_hw::discover_madt(boot_info.rsdp_addr) {
            Some(m) => (m, true),
            None => (crabby_kernel_core::apic::MadtInfo::new(), false),
        };
        let _ =
            writeln!(
            serial,
            "acpi madt: {} lapic={:#x} ioapics={} overrides={} cpus={} (enabled {}) pcat_pic={}",
            if madt_found { "found" } else { "NOT FOUND (defaults)" },
            madt.lapic_address,
            madt.ioapic_count,
            madt.override_count,
            madt.lapic_count,
            madt.lapic_enabled_count,
            madt.pcat_compat
        );

        // ACPI FADT/HPET discovery: parsed and logged only.
        // Nothing drives the fixed PM registers, reset path,
        // or HPET yet; absence/corruption is reported, never
        // papered over with invented values.
        match apic_hw::discover_fadt(boot_info.rsdp_addr) {
            Some(f) => {
                let _ = writeln!(
                    serial,
                    "acpi fadt: found rev={} dsdt={:#x} facs={:#x} sci={} profile={} hw_reduced={} reset={}",
                    f.revision,
                    f.dsdt,
                    f.firmware_ctrl,
                    f.sci_interrupt,
                    f.preferred_pm_profile,
                    f.hw_reduced(),
                    f.reset_register.is_some()
                );
            }
            None => {
                let _ = writeln!(serial, "acpi fadt: NOT FOUND");
            }
        }
        match apic_hw::discover_hpet(boot_info.rsdp_addr) {
            Some(h) => {
                let _ = writeln!(
                    serial,
                    "acpi hpet: found base={:#x} number={} min_tick={}",
                    h.base.address, h.number, h.minimum_tick
                );
            }
            None => {
                let _ = writeln!(serial, "acpi hpet: NOT FOUND");
            }
        }

        // ---- PCI enumeration + virtio/NVMe probe ----
        // Stage 1, firmware identity map: BAR/ECAM MMIO mappings
        // are firmware's (uncacheable device windows). See pci_hw.
        let pci = pci_hw::enumerate_and_probe(boot_info.rsdp_addr, &mut serial);
        if pci.devices > 0 && pci.truncated == 0 && pci.quiesce_failures == 0 {
            let _ = writeln!(serial, "CRABBY-KERNEL-PCI-OK");
        } else if pci.devices > 0 {
            let _ = writeln!(
                serial,
                "pci inventory incomplete/quiesce failures: truncated={} quiesce_failures={}",
                pci.truncated, pci.quiesce_failures
            );
        }
        if pci.virtio_probed > 0 {
            let _ = writeln!(serial, "CRABBY-KERNEL-VIRTIO-PROBE-OK");
        }
        if pci.nvme_probed {
            let _ = writeln!(serial, "CRABBY-KERNEL-NVME-PROBE-OK");
        }

        // ---- Own paging ----
        // Identity-map RAM + framebuffer + the MMIO window below
        // 4 GiB with 2 MiB pages; map stacks high with guard pages;
        // split out uncacheable APIC/IOAPIC pages. See
        // crabby_kernel_core::paging for the honest scope (RW
        // identity, no W^X yet).
        use crabby_kernel_core::paging as pg;
        let fb_end = if boot_info.framebuffer_present != 0 {
            // validate() bounds the geometry inside size_bytes, but
            // base + size can still wrap; identity sizing must not
            // silently under-map the framebuffer.
            // Size from pixels actually drawn, not the claimed
            // framebuffer size.
            let fb_need = (boot_info.framebuffer.stride_pixels as u64)
                .saturating_mul(boot_info.framebuffer.height as u64)
                .saturating_mul(4);
            match boot_info.framebuffer.base.checked_add(fb_need) {
                Some(end) => end,
                None => {
                    let _ = writeln!(serial, "FATAL: framebuffer range overflow");
                    halt_forever();
                }
            }
        } else {
            0
        };
        let identity_gib = match pg::identity_gib_needed(ram_end.max(fb_end)) {
            Ok(g) => g,
            Err(e) => {
                let _ = writeln!(serial, "FATAL: identity map sizing failed: {:?}", e);
                halt_forever();
            }
        };
        let kernel_stack_phys = cpu::alloc_contiguous(&mut frames, pg::KERNEL_STACK_PAGES)
            .unwrap_or_else(|| {
                let _ = writeln!(serial, "FATAL: kernel stack frames unavailable");
                halt_forever();
            });
        let df_stack_phys =
            cpu::alloc_contiguous(&mut frames, pg::IST_STACK_PAGES).unwrap_or_else(|| {
                let _ = writeln!(serial, "FATAL: double-fault stack frames unavailable");
                halt_forever();
            });
        let nmi_stack_phys = cpu::alloc_contiguous(&mut frames, pg::IST_STACK_PAGES)
            .unwrap_or_else(|| {
                let _ = writeln!(serial, "FATAL: NMI stack frames unavailable");
                halt_forever();
            });

        // Heap arena: 256 KiB of contiguous frames, identity-mapped
        // like everything else; initialized in stage 2.
        const HEAP_PAGES: u64 = 64;
        let heap_base = cpu::alloc_contiguous(&mut frames, HEAP_PAGES).unwrap_or_else(|| {
            let _ = writeln!(serial, "FATAL: heap arena frames unavailable");
            halt_forever();
        });

        // Userspace frame pool: 1 MiB for per-process page tables,
        // ELF image pages, user stacks, brk. Bump-allocated in
        // user_hw; no reclaim this rung (docs/USERSPACE.md).
        const USER_POOL_PAGES: u64 = 256;
        let user_pool_base =
            cpu::alloc_contiguous(&mut frames, USER_POOL_PAGES).unwrap_or_else(|| {
                let _ = writeln!(serial, "FATAL: user pool frames unavailable");
                halt_forever();
            });

        let mut store = cpu::HwTableStore {
            frames: &mut frames,
        };
        let identity = match pg::build_identity(&mut store, identity_gib) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(serial, "FATAL: identity map build failed: {:?}", e);
                halt_forever();
            }
        };
        let stack_flags = pg::flags::PRESENT | pg::flags::WRITABLE | pg::flags::NO_EXECUTE;
        let map_stack = |store: &mut cpu::HwTableStore,
                         base_va: u64,
                         base_phys: u64,
                         pages: u64|
         -> Result<(), pg::PagingError> {
            for i in 0..pages {
                pg::map_page_4k(
                    store,
                    identity.root_phys,
                    base_va + i * pg::PAGE_SIZE,
                    base_phys + i * pg::PAGE_SIZE,
                    stack_flags,
                )?;
            }
            Ok(())
        };
        let stacks_mapped = map_stack(
            &mut store,
            pg::kernel_stack_base_va(),
            kernel_stack_phys,
            pg::KERNEL_STACK_PAGES,
        )
        .and_then(|_| {
            map_stack(
                &mut store,
                pg::df_stack_guard_va() + pg::PAGE_SIZE,
                df_stack_phys,
                pg::IST_STACK_PAGES,
            )
        })
        .and_then(|_| {
            map_stack(
                &mut store,
                pg::nmi_stack_guard_va() + pg::PAGE_SIZE,
                nmi_stack_phys,
                pg::IST_STACK_PAGES,
            )
        });
        if let Err(e) = stacks_mapped {
            let _ = writeln!(serial, "FATAL: stack mapping failed: {:?}", e);
            halt_forever();
        }
        // Uncacheable MMIO pages for LAPIC/IOAPIC: hardware
        // bases (MSR LAPIC, keyboard-owning IOAPIC) plus MADT
        // claims if they differ. Failure is fatal: cached MMIO
        // EOI is not a working timer.
        let ioapic_addr = apic_hw::keyboard_ioapic_addr(&madt)
            .unwrap_or(crabby_kernel_core::apic::DEFAULT_IOAPIC_BASE);
        let lapic_msr = apic_hw::lapic_msr_base();
        for mmio in [madt.lapic_address, lapic_msr, ioapic_addr] {
            if mmio == 0 {
                continue;
            }
            let page = mmio & !(pg::PAGE_SIZE - 1);
            if pg::map_page_4k(
                &mut store,
                identity.root_phys,
                page,
                page,
                pg::flags::MMIO_UC,
            )
            .is_err()
                || pg::translate(&store, identity.root_phys, page)
                    .is_none_or(|t| t.flags & pg::flags::CACHE_DISABLE == 0)
            {
                let _ = writeln!(serial, "FATAL: MMIO UC mapping failed for {:#x}", page);
                halt_forever();
            }
        }

        // Software-walk verification before trusting CR3 to it.
        let walk_identity = pg::translate(&store, identity.root_phys, 0x10_0000);
        let walk_stack = pg::translate(&store, identity.root_phys, pg::kernel_stack_top_va() - 8);
        let walk_guard = pg::translate(&store, identity.root_phys, pg::kernel_stack_guard_va());
        let walk_ok = matches!(walk_identity, Some(t) if t.phys == 0x10_0000)
            && matches!(walk_stack, Some(t) if t.phys == kernel_stack_phys + pg::KERNEL_STACK_PAGES * pg::PAGE_SIZE - 8)
            && walk_guard.is_none();
        let _ = writeln!(
            serial,
            "paging: identity {} GiB, {} tables, walk identity/stack/guard {}",
            identity_gib,
            identity.tables_used,
            if walk_ok { "ok" } else { "MISMATCH" }
        );
        if !walk_ok {
            let _ = writeln!(serial, "FATAL: page-table walk verification failed");
            halt_forever();
        }
        let frames_allocated = store.frames.allocated_frames();

        // Load our page tables. Identity mapping makes this safe
        // mid-function: code, firmware stack, serial, GOP all keep
        // their addresses.
        let nx_on = unsafe { cpu::enable_nxe() };
        if !nx_on {
            let _ = writeln!(serial, "warn: CPU has no NX; stack NX bits unenforced");
        }
        unsafe {
            cpu::write_cr3(identity.root_phys);
            cpu::enable_cr0_write_protect();
        }
        let cr3 = cpu::read_cr3();
        // Prove the high stack mapping is live: write via the high
        // VA, read back via the identity-mapped physical address.
        let pattern: u64 = 0xC0FF_EE00_1234_5678;
        let stack_test_va = pg::kernel_stack_top_va() - 16;
        let stack_test_phys = kernel_stack_phys + pg::KERNEL_STACK_PAGES * pg::PAGE_SIZE - 16;
        unsafe {
            core::ptr::write_volatile(stack_test_va as *mut u64, pattern);
        }
        let readback = unsafe { core::ptr::read_volatile(stack_test_phys as *const u64) };
        let _ = writeln!(
            serial,
            "paging: cr3={:#x} (expected {:#x}) high-stack write/read {}",
            cr3,
            identity.root_phys,
            if readback == pattern {
                "ok"
            } else {
                "MISMATCH"
            }
        );
        if cr3 != identity.root_phys || readback != pattern {
            let _ = writeln!(serial, "FATAL: paging switch verification failed");
            halt_forever();
        }

        // ---- Own GDT/TSS/IDT (interrupts still off) ----
        unsafe {
            cpu::load_gdt_tss(
                pg::kernel_stack_top_va(),
                pg::df_stack_top_va(),
                pg::nmi_stack_top_va(),
            );
            cpu::load_idt();
        }
        let _ = writeln!(
            serial,
            "gdt/idt loaded; switching to own stack at {:#x} (guard {:#x})",
            pg::kernel_stack_top_va(),
            pg::kernel_stack_guard_va()
        );

        unsafe {
            *core::ptr::addr_of_mut!(STAGE2) = Some(Stage2State {
                boot_info: *boot_info,
                live_regions: live,
                truncated_regions: truncated,
                usable_mib,
                first_frame,
                pci,
                heap_base,
                heap_len: (HEAP_PAGES * 4096) as usize,
                kernel_stack_phys,
                df_stack_phys,
                nmi_stack_phys,
                user_pool_base,
                user_pool_pages: USER_POOL_PAGES,
                identity_gib,
                tables_used: identity.tables_used,
                frames_allocated,
                cr3,
                madt_found,
                madt,
                fb_base: if boot_info.framebuffer_present != 0 {
                    boot_info.framebuffer.base
                } else {
                    0
                },
                fb_end,
            });
            cpu::switch_stack_and_call(pg::kernel_stack_top_va(), kernel_stage2);
        }
    }

    /// Stage 2: running on our own stack, GDT/IDT, and page tables.
    /// Self-test exceptions, bring up APIC timer + PS/2 keyboard
    /// IRQ, then wait for both to prove themselves.
    extern "C" fn kernel_stage2() -> ! {
        use core::sync::atomic::Ordering;
        use crabby_kernel_core::paging as pg;
        use crabby_kernel_core::ps2::ScancodeDecoder;

        let state = unsafe { (*core::ptr::addr_of!(STAGE2)).unwrap() };
        let boot_info = &state.boot_info;
        let mut serial = Serial;

        let rsp = cpu::current_rsp();
        let (cs, ss, tr) = cpu::selectors();
        let (gdt_base, gdt_limit) = cpu::gdt_base_limit();
        let (idt_base, idt_limit) = cpu::idt_base_limit();
        let rsp_ok = rsp >= pg::kernel_stack_base_va() && rsp < pg::kernel_stack_top_va();
        let _ = writeln!(
            serial,
            "CRABBY-KERNEL-STAGE2 own stack rsp={:#x} in-range={} cs={:#x} ss={:#x} tr={:#x}",
            rsp, rsp_ok, cs, ss, tr
        );
        let _ = writeln!(
            serial,
            "gdt base={:#x} limit={} idt base={:#x} limit={} cr3={:#x}",
            gdt_base,
            gdt_limit,
            idt_base,
            idt_limit,
            cpu::read_cr3()
        );
        if !rsp_ok || cs != crabby_kernel_core::x86::SEL_KERNEL_CODE {
            let _ = writeln!(serial, "CRABBY-KERNEL-FAIL stack/selector verification");
            halt_forever();
        }

        // Exception self-test 1: int3 must land in our handler and
        // return.
        unsafe { core::arch::asm!("int3", options(nomem, nostack)) };
        let breakpoints = cpu::BREAKPOINTS.load(Ordering::Relaxed);
        let _ = writeln!(serial, "self-test int3: breakpoints={}", breakpoints);

        // Exception self-test 2: read the stack guard page; the #PF
        // handler must see CR2 in the guard page and skip the
        // 2-byte faulting instruction.
        cpu::EXPECT_GUARD_FAULT.store(true, Ordering::Relaxed);
        let guard_addr = pg::kernel_stack_guard_va() + 0x123;
        unsafe {
            let _byte: u8;
            core::arch::asm!(
                "mov al, [rcx]",
                in("rcx") guard_addr,
                lateout("al") _byte,
                options(nostack),
            );
        }
        let guard_faults = cpu::GUARD_FAULTS.load(Ordering::Relaxed);
        let guard_cr2 = cpu::GUARD_FAULT_CR2.load(Ordering::Relaxed);
        let _ = writeln!(
            serial,
            "self-test guard page: faults={} cr2={:#x}",
            guard_faults, guard_cr2
        );
        if breakpoints != 1 || guard_faults != 1 {
            let _ = writeln!(serial, "CRABBY-KERNEL-FAIL exception self-tests");
            halt_forever();
        }

        // ---- Interrupts: PIC off, LAPIC + IOAPIC + PS/2 ----
        apic_hw::mask_legacy_pic();
        let lapic = match apic_hw::init_lapic(&state.madt) {
            Some(info) => info,
            None => {
                let _ = writeln!(serial, "CRABBY-KERNEL-FAIL no local APIC (CPUID)");
                halt_forever();
            }
        };
        let _ = writeln!(
            serial,
            "lapic: id={} version={:#x} mode={} mmio={:#x}",
            lapic.id,
            lapic.version,
            if lapic.x2apic { "x2apic" } else { "xapic-mmio" },
            lapic.mmio_base
        );
        let ioapic = apic_hw::init_ioapic(&state.madt, lapic.id);
        match &ioapic {
            Some(setup) => {
                let _ = writeln!(
                    serial,
                    "ioapic: id={} version={:#x} max_entry={} keyboard gsi={} pin={} vector={:#x}",
                    setup.id,
                    setup.version,
                    setup.max_redir_entry,
                    setup.keyboard_gsi,
                    setup.keyboard_pin,
                    crabby_kernel_core::x86::VEC_KEYBOARD
                );
            }
            None => {
                let _ = writeln!(serial, "ioapic: keyboard routing unavailable");
            }
        }
        let ps2 = ps2_hw::init();
        let _ = writeln!(
            serial,
            "ps2: present={} self_test={} config={:#x} keyboard_ack={}",
            ps2.controller_present, ps2.self_test_ok, ps2.config, ps2.keyboard_ack
        );

        let timer = apic_hw::start_timer_periodic(100);
        let _ = writeln!(
            serial,
            "apic timer: {} hz nominal, divide={}, initial={}, calibrated={} ({} ticks/10ms via PIT)",
            timer.hz, timer.divide, timer.initial_count, timer.calibrated,
            timer.calibration_ticks_10ms
        );
        if ioapic.is_some() && ps2.controller_present && ps2.self_test_ok && ps2.keyboard_ack {
            apic_hw::unmask_keyboard_irq();
        }

        cpu::sti();
        let _ = writeln!(serial, "CRABBY-KERNEL-IRQ-READY interrupts enabled");

        // Phase A: prove the timer fires (spin, bounded by TSC so a
        // dead timer fails instead of hanging).
        let wait_start_tsc = cpu::rdtsc();
        while cpu::ticks() < 5 {
            if cpu::rdtsc().wrapping_sub(wait_start_tsc) > 5_000_000_000 {
                let _ = writeln!(
                    serial,
                    "CRABBY-KERNEL-FAIL apic timer did not tick (ticks={})",
                    cpu::ticks()
                );
                cpu::cli();
                halt_forever();
            }
            cpu::pause();
        }
        let _ = writeln!(serial, "apic timer ticking: ticks={}", cpu::ticks());

        // ---- Heap + cooperative scheduler self-tests ----
        // Timer is live, so task sleeps measure real ticks.
        if !heap_hw::init(state.heap_base, state.heap_len, &mut serial)
            || !heap_hw::self_test(&mut serial)
        {
            let _ = writeln!(serial, "CRABBY-KERNEL-FAIL heap self-test");
            cpu::cli();
            halt_forever();
        }
        let _ = writeln!(serial, "CRABBY-KERNEL-HEAP-OK");
        if !sched_hw::run_self_test(&mut serial) {
            let _ = writeln!(serial, "CRABBY-KERNEL-FAIL scheduler self-test");
            cpu::cli();
            halt_forever();
        }
        let _ = writeln!(serial, "CRABBY-KERNEL-SCHED-OK");

        // ---- Userspace: ELF load + syscalls + preemption ----
        let user_cfg = user_hw::UserTestConfig {
            pool_base: state.user_pool_base,
            pool_pages: state.user_pool_pages,
            identity_gib: state.identity_gib,
            kernel_stack_phys: state.kernel_stack_phys,
            df_stack_phys: state.df_stack_phys,
            nmi_stack_phys: state.nmi_stack_phys,
            lapic_addr: {
                let msr = apic_hw::lapic_msr_base();
                if msr != 0 {
                    msr
                } else {
                    state.madt.lapic_address
                }
            },
            ioapic_addr: apic_hw::keyboard_ioapic_addr(&state.madt)
                .unwrap_or(crabby_kernel_core::apic::DEFAULT_IOAPIC_BASE),
            reserved: [
                (
                    state.user_pool_base,
                    state.user_pool_base + state.user_pool_pages * 4096,
                ),
                (state.heap_base, state.heap_base + state.heap_len as u64),
                (
                    state.kernel_stack_phys,
                    state.kernel_stack_phys + pg::KERNEL_STACK_PAGES * 4096,
                ),
                (
                    state.df_stack_phys,
                    state.df_stack_phys + pg::IST_STACK_PAGES * 4096,
                ),
                (
                    state.nmi_stack_phys,
                    state.nmi_stack_phys + pg::IST_STACK_PAGES * 4096,
                ),
                (state.fb_base, state.fb_end),
                (0, 0x10_0000),             // low 1 MiB: IVT/BIOS/legacy MMIO
                (0xFEC0_0000, 0x1000_0000), // IOAPIC/LAPIC MMIO window
            ],
            reserved_count: 8,
        };
        if !user_hw::run_self_test(&user_cfg, &mut serial) {
            let _ = writeln!(serial, "CRABBY-KERNEL-FAIL userspace self-test");
            cpu::cli();
            halt_forever();
        }
        let _ = writeln!(serial, "CRABBY-KERNEL-USER-OK");
        let _ = writeln!(serial, "CRABBY-KERNEL-ELF-OK");
        let _ = writeln!(serial, "CRABBY-KERNEL-SYSCALL-OK");
        let _ = writeln!(serial, "CRABBY-KERNEL-PREEMPT-OK");

        // Phase B: wait for 50 ticks total (~0.5 s at 100 Hz) and a
        // decoded keyboard key press, bounded by TSC. The QEMU
        // smoke script injects a key via the monitor after seeing
        // IRQ-READY; on real hardware a human presses one.
        let mut decoder = ScancodeDecoder::new();
        let mut key_pressed = false;
        let mut last_ascii: u8 = 0;
        while cpu::ticks() < 50 || !key_pressed {
            if cpu::rdtsc().wrapping_sub(wait_start_tsc) > 30_000_000_000 {
                break;
            }
            // Drain scancodes (mask IRQs around the ring pop);
            // poll fallback for bytes stranded without an edge.
            cpu::cli();
            ps2_hw::poll();
            cpu::sti();
            loop {
                cpu::cli();
                let byte = ps2_hw::pop_scancode();
                cpu::sti();
                let Some(byte) = byte else { break };
                if let Some(ev) = decoder.feed(byte) {
                    let _ = write!(
                        serial,
                        "key: scancode={:#x} extended={} pressed={} ascii=",
                        ev.code, ev.extended, ev.pressed
                    );
                    match ev.ascii {
                        Some(b'\n') => {
                            let _ = writeln!(serial, "<enter>");
                        }
                        Some(b' ') => {
                            let _ = writeln!(serial, "<space>");
                        }
                        Some(c) if c.is_ascii_graphic() => {
                            let _ = writeln!(serial, "'{}'", c as char);
                        }
                        Some(c) => {
                            let _ = writeln!(serial, "<{:#x}>", c);
                        }
                        None => {
                            let _ = writeln!(serial, "<none>");
                        }
                    }
                    if ev.pressed {
                        if let Some(c) = ev.ascii {
                            key_pressed = true;
                            last_ascii = c;
                        }
                    }
                }
            }
            // Pause, not hlt: the TSC deadline above must be
            // rechecked even if the timer stops.
            cpu::pause();
        }
        let elapsed_tsc = cpu::rdtsc().wrapping_sub(wait_start_tsc);
        let ticks = cpu::ticks();
        let keyboard_irqs = cpu::KEYBOARD_IRQS.load(Ordering::Relaxed);

        // Summary to ring log, serial, and framebuffer console.
        let log = unsafe { &mut *core::ptr::addr_of_mut!(BOOT_LOG) };
        let _ = writeln!(log, "Crabby kernel prototype: hello from ring 0");
        let _ = writeln!(
            log,
            "memory: {} regions ({} truncated), {} MiB usable, first frame {:#x}",
            state.live_regions, state.truncated_regions, state.usable_mib, state.first_frame
        );
        let _ = writeln!(
            log,
            "paging: own CR3 {:#x}, identity {} GiB ({} tables, {} frames), stacks high+guard",
            state.cr3, state.identity_gib, state.tables_used, state.frames_allocated
        );
        let _ = writeln!(
            log,
            "cpu: own GDT/IDT/TSS, own stack, int3+guard-fault self-tests ok"
        );
        let _ = writeln!(
            log,
            "irq: apic timer {} ticks, keyboard {} irqs, spurious {}, apic errors {}, unexpected {}",
            ticks,
            keyboard_irqs,
            cpu::SPURIOUS_IRQS.load(Ordering::Relaxed),
            cpu::APIC_ERROR_IRQS.load(Ordering::Relaxed),
            cpu::UNEXPECTED_IRQS.load(Ordering::Relaxed)
        );
        let _ = writeln!(
            log,
            "pci: {} devices ({} bridges, {} truncated), {} buses, ecam_windows={}, bound={} denied={} design_only={} unmatched={} (probe policy, no DMA)",
            state.pci.devices, state.pci.bridges, state.pci.truncated, state.pci.buses, state.pci.ecam_windows,
            state.pci.bound, state.pci.denied, state.pci.design_only, state.pci.unmatched
        );
        let _ = writeln!(
            log,
            "probe: virtio probed={} (net={} blk={} version1={}), nvme probed={} v{}.{} mqes={} ready={}",
            state.pci.virtio_probed, state.pci.virtio_net, state.pci.virtio_blk,
            state.pci.virtio_version1, state.pci.nvme_probed, state.pci.nvme_major,
            state.pci.nvme_minor, state.pci.nvme_mqes, state.pci.nvme_ready
        );
        let _ = writeln!(
            log,
            "heap+sched: {} KiB arena self-test ok; cooperative tasks alpha/beta/gamma exited (see serial)",
            state.heap_len / 1024
        );
        let _ = writeln!(
            log,
            "userspace: init-a/init-b ELF processes preempted to completion, rogue killed on kernel-page fault (see serial)"
        );
        let _ = writeln!(
            log,
            "status: BSP only (madt_found={}); ring-3 userspace subset (ELF/syscall/preempt), kernel not preemptible; identity RW supervisor (user pages W^X)",
            state.madt_found
        );

        let dropped = log.dropped();
        if dropped > 0 {
            let _ = writeln!(serial, "boot log truncated: {} bytes dropped", dropped);
        }
        let mut replay = [0u8; 4096];
        let n = log.read_into(&mut replay);
        if let Ok(text) = core::str::from_utf8(&replay[..n]) {
            let _ = write!(serial, "{}", text);
            if boot_info.framebuffer_present != 0 {
                let fb = &boot_info.framebuffer;
                let pixels = unsafe {
                    core::slice::from_raw_parts_mut(
                        fb.base as *mut u32,
                        (fb.stride_pixels as usize) * (fb.height as usize),
                    )
                };
                if let Some(mut console) = FramebufferConsole::new(
                    pixels,
                    fb.width as usize,
                    fb.height as usize,
                    fb.stride_pixels as usize,
                    PixelFormat::from_gop(fb.pixel_format).unwrap(),
                ) {
                    console.write_str(text);
                    // Verdict markers are drawn only after the
                    // serial verdict below decides them.
                    if key_pressed && ticks >= 50 {
                        console.write_str("\nCRABBY-KERNEL-CPU-IRQ-OK\n");
                        console.write_str("CRABBY-KERNEL-HELLO-OK\n");
                    }
                }
            }
        }
        let _ = writeln!(
            serial,
            "irq wait: ticks={} keyboard_irqs={} key_pressed={} last_ascii={:#x} dropped_scancodes={} elapsed_tsc={}",
            ticks,
            keyboard_irqs,
            key_pressed,
            last_ascii,
            ps2_hw::dropped_scancodes(),
            elapsed_tsc
        );
        if key_pressed && ticks >= 50 {
            let _ = writeln!(serial, "CRABBY-KERNEL-CPU-IRQ-OK");
        } else if ticks >= 50 {
            let _ = writeln!(
                serial,
                "CRABBY-KERNEL-CPU-OK-NO-KEY (timer ok; no keyboard IRQ seen)"
            );
        } else {
            let _ = writeln!(serial, "CRABBY-KERNEL-FAIL irq wait timed out");
            cpu::cli();
            halt_forever();
        }
        let _ = writeln!(serial, "CRABBY-KERNEL-HELLO-OK");
        cpu::cli();
        halt_forever();
    }

    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        cpu::cli();
        let mut serial = Serial;
        let _ = writeln!(serial, "CRABBY-KERNEL-PANIC: {}", info.message());
        if let Some(loc) = info.location() {
            let _ = writeln!(serial, "  at {}:{}", loc.file(), loc.line());
        }
        halt_forever()
    }

    // Compiler-emitted memory intrinsics. Volatile byte loops prevent
    // the optimizer from turning these into calls to themselves.
    #[no_mangle]
    pub unsafe extern "C" fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
        let (dst, src) = (dst as *mut u8, src as *const u8);
        for i in 0..n {
            core::ptr::write_volatile(dst.add(i), core::ptr::read_volatile(src.add(i)));
        }
        dst as *mut c_void
    }
    #[no_mangle]
    pub unsafe extern "C" fn memmove(
        dst: *mut c_void,
        src: *const c_void,
        n: usize,
    ) -> *mut c_void {
        let (dst, src) = (dst as *mut u8, src as *const u8);
        if (dst as usize) < (src as usize) {
            memcpy(dst as *mut c_void, src as *const c_void, n)
        } else {
            let mut i = n;
            while i > 0 {
                i -= 1;
                core::ptr::write_volatile(dst.add(i), core::ptr::read_volatile(src.add(i)));
            }
            dst as *mut c_void
        }
    }
    #[no_mangle]
    pub unsafe extern "C" fn memset(dst: *mut c_void, value: i32, n: usize) -> *mut c_void {
        let dst = dst as *mut u8;
        for i in 0..n {
            core::ptr::write_volatile(dst.add(i), value as u8);
        }
        dst as *mut c_void
    }
    #[no_mangle]
    pub unsafe extern "C" fn memcmp(a: *const c_void, b: *const c_void, n: usize) -> i32 {
        let (a, b) = (a as *const u8, b as *const u8);
        for i in 0..n {
            let (x, y) = (
                core::ptr::read_volatile(a.add(i)),
                core::ptr::read_volatile(b.add(i)),
            );
            if x != y {
                return x as i32 - y as i32;
            }
        }
        0
    }
}
