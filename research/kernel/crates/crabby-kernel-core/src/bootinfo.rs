//! Boot information handed from the UEFI stage to `kernel_main`.
//!
//! In this prototype the bootloader and kernel are one unified UEFI
//! image, so the handoff is a plain struct passed by value. The struct
//! is nevertheless `#[repr(C)]`, versioned, and magic-checked, because
//! the next step (separate kernel ELF loaded by the bootloader, see
//! README "Roadmap") turns this into a real ABI across images, at
//! which point layout stability starts to matter.

/// "CRAB" in little-endian ASCII, plus a format tag in the high bytes.
pub const BOOT_INFO_MAGIC: u64 = 0x4352_4142_4b45_524e; // "CRABKERN"
pub const BOOT_INFO_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct FramebufferInfo {
    /// Physical address of the linear framebuffer (GOP FrameBufferBase).
    pub base: u64,
    /// Total framebuffer size in bytes (GOP FrameBufferSize).
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    /// Pixels per scan line (may exceed `width`).
    pub stride_pixels: u32,
    /// GOP pixel format: 0 = RGBX, 1 = BGRX, 2 = bitmask, 3 = BltOnly.
    /// Only 0 and 1 are supported by the console; see console::PixelFormat.
    pub pixel_format: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct BootInfo {
    pub magic: u64,
    pub version: u32,
    pub _reserved0: u32,
    /// `None`-equivalent when `framebuffer_present == 0` (BltOnly GOP or
    /// no GOP at all: serial-only boot). Kept as flag + struct rather
    /// than `Option` so the layout is a stable C ABI.
    pub framebuffer_present: u32,
    pub _reserved1: u32,
    pub framebuffer: FramebufferInfo,
    /// Physical address of the final UEFI memory map buffer (the one
    /// whose map key was accepted by ExitBootServices).
    pub memory_map_addr: u64,
    pub memory_map_size: u64,
    pub memory_descriptor_size: u64,
    pub memory_descriptor_version: u32,
    pub _reserved2: u32,
    /// Physical address of the ACPI RSDP, or 0 if firmware gave none.
    pub rsdp_addr: u64,
    /// Physical address of UEFI Runtime Services, for later use
    /// (reset, variables, time). Not called by this prototype after
    /// ExitBootServices; recorded so the field exists in the ABI.
    pub runtime_services_addr: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootInfoError {
    BadMagic,
    UnsupportedVersion(u32),
    /// Framebuffer claimed present but geometry is impossible.
    BadFramebuffer,
    /// Memory map descriptor size smaller than the known descriptor.
    BadMemoryMap,
}

impl BootInfo {
    pub fn new() -> Self {
        BootInfo {
            magic: BOOT_INFO_MAGIC,
            version: BOOT_INFO_VERSION,
            _reserved0: 0,
            framebuffer_present: 0,
            _reserved1: 0,
            framebuffer: FramebufferInfo {
                base: 0,
                size_bytes: 0,
                width: 0,
                height: 0,
                stride_pixels: 0,
                pixel_format: 0,
            },
            memory_map_addr: 0,
            memory_map_size: 0,
            memory_descriptor_size: 0,
            memory_descriptor_version: 0,
            _reserved2: 0,
            rsdp_addr: 0,
            runtime_services_addr: 0,
        }
    }

    pub fn validate(&self) -> Result<(), BootInfoError> {
        if self.magic != BOOT_INFO_MAGIC {
            return Err(BootInfoError::BadMagic);
        }
        if self.version != BOOT_INFO_VERSION {
            return Err(BootInfoError::UnsupportedVersion(self.version));
        }
        // Reserved fields are part of the ABI: nonzero means a
        // different (forged/future) layout than we parse.
        if self._reserved0 != 0 || self._reserved1 != 0 || self._reserved2 != 0 {
            return Err(BootInfoError::BadMagic);
        }
        if self.framebuffer_present > 1 {
            return Err(BootInfoError::BadFramebuffer);
        }
        if self.framebuffer_present != 0 {
            let fb = &self.framebuffer;
            // stride * height * 4 must fit inside the reported size,
            // computed in u64 with checked math: firmware is trusted
            // but not infallible, and a bad geometry here would turn
            // into wild writes in the console.
            let need = (fb.stride_pixels as u64)
                .checked_mul(fb.height as u64)
                .and_then(|px| px.checked_mul(4));
            let ok = fb.base != 0
                // Pixel writes are u32: a misaligned base or a
                // base+size wrapping past 2^64 turns the console
                // slice construction into wild memory.
                && fb.base % 4 == 0
                && fb.base.checked_add(fb.size_bytes).is_some()
                && fb.width > 0
                && fb.height > 0
                && fb.stride_pixels >= fb.width
                && fb.pixel_format <= 1
                && matches!(need, Some(n) if n <= fb.size_bytes);
            if !ok {
                return Err(BootInfoError::BadFramebuffer);
            }
        }
        // UEFI memory descriptor v1 is 40 bytes; descriptor size may
        // be larger (future fields) but never smaller.
        if self.memory_map_addr == 0
            // efi_main allocates a 64 KiB map buffer; a larger
            // claimed map slices past that allocation.
            || self.memory_map_size > 64 * 1024
            || self.memory_descriptor_size < 40
            || self.memory_descriptor_size > 1024
            || self.memory_map_size < self.memory_descriptor_size
            // Only descriptor version 1 is understood; a forged
            // version would be parsed with v1 offsets anyway.
            || self.memory_descriptor_version != 1
            // A partial trailing descriptor is not a descriptor.
            || self.memory_map_size % self.memory_descriptor_size != 0
            || self
                .memory_map_addr
                .checked_add(self.memory_map_size)
                .is_none()
        {
            return Err(BootInfoError::BadMemoryMap);
        }
        Ok(())
    }
}

impl Default for BootInfo {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> BootInfo {
        let mut b = BootInfo::new();
        b.memory_map_addr = 0x1000;
        b.memory_map_size = 40 * 16;
        b.memory_descriptor_size = 40;
        b.memory_descriptor_version = 1;
        b
    }

    #[test]
    fn valid_serial_only_boot_info() {
        assert_eq!(valid().validate(), Ok(()));
    }

    #[test]
    fn bad_magic_and_version_rejected() {
        let mut b = valid();
        b.magic = 0;
        assert_eq!(b.validate(), Err(BootInfoError::BadMagic));
        let mut b = valid();
        b.version = 99;
        assert_eq!(b.validate(), Err(BootInfoError::UnsupportedVersion(99)));
    }

    #[test]
    fn framebuffer_geometry_checked() {
        let mut b = valid();
        b.framebuffer_present = 1;
        b.framebuffer = FramebufferInfo {
            base: 0x8000_0000,
            size_bytes: 1024 * 768 * 4,
            width: 1024,
            height: 768,
            stride_pixels: 1024,
            pixel_format: 1,
        };
        assert_eq!(b.validate(), Ok(()));

        // Stride smaller than width.
        b.framebuffer.stride_pixels = 512;
        assert_eq!(b.validate(), Err(BootInfoError::BadFramebuffer));
        // Size too small for geometry.
        b.framebuffer.stride_pixels = 1024;
        b.framebuffer.size_bytes = 1024;
        assert_eq!(b.validate(), Err(BootInfoError::BadFramebuffer));
        // BltOnly format must not be claimed as a linear framebuffer.
        b.framebuffer.size_bytes = 1024 * 768 * 4;
        b.framebuffer.pixel_format = 3;
        assert_eq!(b.validate(), Err(BootInfoError::BadFramebuffer));
    }

    #[test]
    fn memory_map_shape_checked() {
        let mut b = valid();
        b.memory_descriptor_size = 32;
        assert_eq!(b.validate(), Err(BootInfoError::BadMemoryMap));
        let mut b = valid();
        b.memory_map_addr = 0;
        assert_eq!(b.validate(), Err(BootInfoError::BadMemoryMap));
        // Forged descriptor version / partial descriptor / wrap.
        let mut b = valid();
        b.memory_descriptor_version = 99;
        assert_eq!(b.validate(), Err(BootInfoError::BadMemoryMap));
        let mut b = valid();
        b.memory_map_size += 8;
        assert_eq!(b.validate(), Err(BootInfoError::BadMemoryMap));
        let mut b = valid();
        b.memory_map_addr = u64::MAX - 39;
        assert_eq!(b.validate(), Err(BootInfoError::BadMemoryMap));
        // Framebuffer base+size wrapping, and misaligned base.
        let mut b = valid();
        b.framebuffer_present = 1;
        b.framebuffer = FramebufferInfo {
            base: u64::MAX - 3,
            size_bytes: 16,
            width: 1,
            height: 1,
            stride_pixels: 1,
            pixel_format: 1,
        };
        assert_eq!(b.validate(), Err(BootInfoError::BadFramebuffer));
        b.framebuffer.base = 0x8000_0001;
        b.framebuffer.size_bytes = 4096;
        assert_eq!(b.validate(), Err(BootInfoError::BadFramebuffer));
    }
}

#[cfg(test)]
mod hostile_round3_tests {
    use super::*;
    fn valid() -> BootInfo {
        let mut b = BootInfo::new();
        b.memory_map_addr = 0x1000;
        b.memory_map_size = 40 * 16;
        b.memory_descriptor_size = 40;
        b.memory_descriptor_version = 1;
        b
    }
    #[test]
    fn reserved_and_present_flag_forgery_rejected() {
        let mut b = valid();
        b._reserved0 = 1;
        assert!(b.validate().is_err());
        let mut b = valid();
        b.framebuffer_present = 2;
        assert!(b.validate().is_err());
        // Map larger than the 64 KiB buffer efi_main allocated:
        // kernel_main would slice past the allocation.
        let mut b = valid();
        b.memory_map_size = 40 * 4096;
        assert_eq!(b.validate(), Err(BootInfoError::BadMemoryMap));
        // Absurd descriptor stride.
        let mut b = valid();
        b.memory_descriptor_size = 8192;
        b.memory_map_size = 8192;
        assert_eq!(b.validate(), Err(BootInfoError::BadMemoryMap));
    }
}
