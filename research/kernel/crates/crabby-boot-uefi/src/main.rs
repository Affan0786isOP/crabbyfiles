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
//!   6. `kernel_main`: validates BootInfo, sanitizes the memory map,
//!      initializes the frame allocator, draws the hello + boot
//!      statistics to the framebuffer console, registers the built-in
//!      driver descriptors, prints the smoke-test marker, halts.
//!
//! Honest limits (see ../../README.md for the full matrix): we still
//! run on firmware page tables (identity map), firmware GDT/IDT, and
//! the firmware stack. No interrupts are handled, no timer is
//! programmed, no second CPU is started, no device beyond serial+GOP
//! is touched. This proves the boot path and the core logic, nothing
//! more.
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
    use core::ffi::c_void;
    use core::fmt::Write as _;
    use crabby_kernel_core::bootinfo::{BootInfo, FramebufferInfo};
    use crabby_kernel_core::console::{FramebufferConsole, PixelFormat};
    use crabby_kernel_core::driver::{builtin, Capabilities, Registry};
    use crabby_kernel_core::log::RingLog;
    use crabby_kernel_core::memmap::{
        sanitize, usable_bytes, FrameAllocator, MemoryKind, MemoryRegion,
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
    static mut REGIONS: [MemoryRegion; 512] = [MemoryRegion {
        start: 0,
        len: 0,
        kind: MemoryKind::Reserved,
    }; 512];
    static mut BOOT_LOG: RingLog<4096> = RingLog::new();

    fn con_out_print(st: *mut SystemTable, msg: &[u16]) {
        unsafe {
            let con_out = (*st).con_out;
            if !con_out.is_null() {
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
        let _ = writeln!(serial, "CRABBY-BOOT-STAGE1 serial up");
        let _ = writeln!(
            serial,
            "Crabby kernel research prototype (UEFI unified bootloader+kernel hello)"
        );
        con_out_print(
            system_table,
            &utf16!("Crabby kernel research prototype\r\n"),
        );

        let boot_services = unsafe { (*system_table).boot_services };
        if boot_services.is_null() {
            let _ = writeln!(serial, "FATAL: no boot services table");
            return 0x8000_0000_0000_0001;
        }

        // Disable the 5-minute firmware watchdog; we intend to halt
        // on screen, not get reset mid-inspection.
        unsafe {
            let _ = ((*boot_services).set_watchdog_timer)(0, 0, 0, core::ptr::null_mut());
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
                if !mode.is_null() && !(*mode).info.is_null() {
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
            for i in 0..count {
                let entry = &*tables.add(i);
                if entry.guid == ACPI_20_GUID || entry.guid == ACPI_10_GUID {
                    boot_info.rsdp_addr = entry.vendor_table as u64;
                    if entry.guid == ACPI_20_GUID {
                        break; // prefer 2.0; keep scanning past a 1.0 hit
                    }
                }
            }
            let _ = writeln!(serial, "acpi rsdp at {:#x}", boot_info.rsdp_addr);
        }

        // --- Memory map + ExitBootServices retry loop ---
        // Allocate the map buffer once, generously; allocating inside
        // the loop would invalidate the map key we are about to use.
        const MAP_BUFFER_SIZE: usize = 64 * 1024;
        let mut map_buffer: *mut c_void = core::ptr::null_mut();
        let status = unsafe {
            // EfiLoaderData = 2: survives ExitBootServices, owned by us.
            ((*boot_services).allocate_pool)(2, MAP_BUFFER_SIZE, &mut map_buffer)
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
            map_size = MAP_BUFFER_SIZE;
            let status = unsafe {
                ((*boot_services).get_memory_map)(
                    &mut map_size,
                    map_buffer as *mut u8,
                    &mut map_key,
                    &mut desc_size,
                    &mut desc_version,
                )
            };
            if status != EFI_SUCCESS {
                let _ = writeln!(serial, "FATAL: GetMemoryMap failed: {:#x}", status);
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

    fn kernel_main(boot_info: &BootInfo) -> ! {
        let mut serial = Serial;
        let _ = writeln!(serial, "CRABBY-KERNEL-ENTRY exit-boot-services ok");

        if let Err(e) = boot_info.validate() {
            let _ = writeln!(serial, "FATAL: invalid boot info: {:?}", e);
            halt_forever();
        }

        // Decode the UEFI memory map into core regions.
        let desc_size = boot_info.memory_descriptor_size as usize;
        let count = (boot_info.memory_map_size as usize) / desc_size;
        let regions = unsafe { &mut *core::ptr::addr_of_mut!(REGIONS) };
        let mut region_count = 0usize;
        let mut truncated = 0usize;
        for i in 0..count {
            let desc = (boot_info.memory_map_addr as usize + i * desc_size) as *const u8;
            let (ty, phys, pages) = unsafe {
                (
                    core::ptr::read_unaligned(desc as *const u32),
                    core::ptr::read_unaligned(desc.add(8) as *const u64),
                    core::ptr::read_unaligned(desc.add(24) as *const u64),
                )
            };
            if region_count < regions.len() {
                regions[region_count] = MemoryRegion {
                    start: phys,
                    len: pages * 4096,
                    kind: MemoryKind::from_uefi_type(ty),
                };
                region_count += 1;
            } else {
                truncated += 1;
            }
        }
        let live = match sanitize(&mut regions[..region_count]) {
            Ok(n) => n,
            Err(e) => {
                let _ = writeln!(serial, "FATAL: memory map sanitize failed: {:?}", e);
                halt_forever();
            }
        };
        let usable_mib = usable_bytes(&regions[..live]) / (1024 * 1024);
        let mut frames = FrameAllocator::new(&regions[..live]);
        let first_frame = frames.allocate_frame();

        // Driver registry: register the built-in descriptors.
        // No bus enumeration exists yet, so zero devices are
        // registered and nothing binds; that is reported, not hidden.
        let mut registry: Registry<16, 16> = Registry::new();
        for d in builtin::ALL {
            let _ = registry.register_driver(*d);
        }
        let _ = Capabilities::NONE; // policy grants nothing pre-enumeration

        // Compose the hello into the ring log first (survives even if
        // both output paths are broken), then emit to serial + GOP.
        let log = unsafe { &mut *core::ptr::addr_of_mut!(BOOT_LOG) };
        let _ = writeln!(log, "Crabby kernel prototype: hello from ring 0");
        let _ = writeln!(
            log,
            "memory: {} regions ({} truncated), {} MiB usable",
            live, truncated, usable_mib
        );
        match first_frame {
            Some(frame) => {
                let _ = writeln!(log, "first free frame: {:#x}", frame);
            }
            None => {
                let _ = writeln!(log, "first free frame: none (no usable memory)");
            }
        }
        let _ = writeln!(log, "acpi rsdp: {:#x}", boot_info.rsdp_addr);
        let _ = writeln!(
            log,
            "drivers registered: {} (devices enumerated: {}, bound: 0 - no bus enumeration yet)",
            registry.driver_count(),
            registry.device_count()
        );
        let _ = writeln!(
            log,
            "status: firmware paging/GDT/IDT/stack still in use; no scheduler, no userspace"
        );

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
                    console.write_str("\nCRABBY-KERNEL-HELLO-OK\n");
                }
            }
        }
        let _ = writeln!(serial, "CRABBY-KERNEL-HELLO-OK");
        halt_forever();
    }

    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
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
