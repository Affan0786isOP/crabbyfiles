//! Vulkan backend exploration (std-only, dynamically loaded).
//!
//! The CPU [`Painter`](crate::Painter) remains the always-works baseline.
//! This module explores the optional GPU path without taking a build-time
//! or link-time dependency on Vulkan: `libvulkan.so.1` is opened with
//! `dlopen` at runtime and every entry point is resolved by name, so the
//! binary still runs on machines with no Vulkan loader or driver at all.
//! In that case every entry point here returns
//! [`GpuError::Unsupported`] instead of failing to start.
//!
//! What is proven here, end to end, with no window system involved:
//! instance creation, physical-device and queue-family enumeration,
//! logical-device creation, an offscreen `R8G8B8A8_UNORM` image cleared
//! with `vkCmdClearColorImage` (no render pass), a copy to a host-visible
//! staging buffer, and CPU readback of the cleared pixels. That is the
//! smallest slice that exercises loader, driver, memory, command
//! submission and synchronisation — the foundation a real GPU painter
//! (pipelines, shaders, swapchain) would build on. On a machine with
//! Mesa lavapipe this runs entirely on the CPU through the Vulkan API,
//! which is exactly what the tests exercise.
//!
//! Non-Unix platforms currently return `Unsupported`; the Windows
//! equivalent would `LoadLibraryW("vulkan-1.dll")` behind the same API.

use std::fmt;

/// Why a GPU operation did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuError {
    /// No Vulkan loader, no device, or no suitable queue on this machine.
    /// Callers should fall back to the CPU renderer.
    Unsupported(String),
    /// A Vulkan call returned a non-success `VkResult`.
    Vulkan { function: &'static str, code: i32 },
    /// Bad caller input (e.g. a zero-sized image).
    InvalidInput(String),
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuError::Unsupported(why) => write!(f, "Vulkan unsupported: {why}"),
            GpuError::Vulkan { function, code } => {
                write!(f, "{function} failed with VkResult {code}")
            }
            GpuError::InvalidInput(why) => write!(f, "invalid GPU input: {why}"),
        }
    }
}

impl std::error::Error for GpuError {}

type Result<T> = std::result::Result<T, GpuError>;

/// One queue family of a physical device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueFamilyInfo {
    pub index: u32,
    /// Raw `VkQueueFlags` (graphics = 0x1, compute = 0x2, transfer = 0x4).
    pub flags: u32,
    pub queue_count: u32,
}

impl QueueFamilyInfo {
    pub fn supports_graphics(&self) -> bool {
        self.flags & 0x1 != 0
    }
    pub fn supports_compute(&self) -> bool {
        self.flags & 0x2 != 0
    }
    pub fn supports_transfer(&self) -> bool {
        // Graphics and compute queues implicitly support transfer work.
        self.flags & 0x7 != 0
    }
}

/// A Vulkan physical device as reported by the loader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    /// Raw `VkPhysicalDeviceType` (0 other, 1 integrated, 2 discrete,
    /// 3 virtual, 4 CPU/software such as lavapipe).
    pub device_type: u32,
    /// Packed Vulkan API version (`major << 22 | minor << 12 | patch`).
    pub api_version: u32,
    pub queue_families: Vec<QueueFamilyInfo>,
}

impl DeviceInfo {
    pub fn is_software(&self) -> bool {
        self.device_type == 4
    }
    fn transfer_queue_family(&self) -> Option<u32> {
        // Prefer a graphics queue (implies transfer), else any transfer.
        self.queue_families
            .iter()
            .find(|q| q.supports_graphics() && q.queue_count > 0)
            .or_else(|| {
                self.queue_families
                    .iter()
                    .find(|q| q.supports_transfer() && q.queue_count > 0)
            })
            .map(|q| q.index)
    }
}

/// Result of [`clear_offscreen`]: the cleared image read back to the CPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearResult {
    pub device_name: String,
    pub width: u32,
    pub height: u32,
    /// Row-major RGBA8 pixels, `width * height` entries.
    pub pixels: Vec<[u8; 4]>,
}

/// Enumerate Vulkan physical devices. `Unsupported` when the loader or
/// any device is missing; never panics on a GPU-less machine.
pub fn probe() -> Result<Vec<DeviceInfo>> {
    imp::probe()
}

/// Clear an offscreen RGBA8 image to `color` (linear float components,
/// clamped by the UNORM conversion) on the first suitable device and
/// read the pixels back. This is the GPU smoke test: if it returns
/// pixels matching `color`, loader, driver, memory, command submission
/// and readback all work.
pub fn clear_offscreen(width: u32, height: u32, color: [f32; 4]) -> Result<ClearResult> {
    if width == 0 || height == 0 {
        return Err(GpuError::InvalidInput(format!(
            "image size {width}x{height} has a zero dimension"
        )));
    }
    if width > 8192 || height > 8192 {
        return Err(GpuError::InvalidInput(format!(
            "image size {width}x{height} exceeds the 8192 exploration limit"
        )));
    }
    imp::clear_offscreen(width, height, color)
}

#[cfg(not(unix))]
mod imp {
    use super::{ClearResult, DeviceInfo, GpuError, Result};

    pub fn probe() -> Result<Vec<DeviceInfo>> {
        Err(GpuError::Unsupported(
            "dynamic Vulkan loading is only implemented on Unix so far".into(),
        ))
    }

    pub fn clear_offscreen(_w: u32, _h: u32, _c: [f32; 4]) -> Result<ClearResult> {
        Err(GpuError::Unsupported(
            "dynamic Vulkan loading is only implemented on Unix so far".into(),
        ))
    }
}

#[cfg(unix)]
mod imp {
    use super::{ClearResult, DeviceInfo, GpuError, QueueFamilyInfo, Result};
    use std::ffi::{c_char, c_void, CString};
    use std::ptr;

    // ---- dlopen -------------------------------------------------------

    const RTLD_NOW: i32 = 2;
    const RTLD_LOCAL: i32 = 0;

    extern "C" {
        fn dlopen(filename: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> i32;
    }

    struct Library(*mut c_void);

    impl Library {
        fn open() -> Result<Library> {
            for name in ["libvulkan.so.1", "libvulkan.so"] {
                let cname = CString::new(name).expect("static name");
                let handle = unsafe { dlopen(cname.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
                if !handle.is_null() {
                    return Ok(Library(handle));
                }
            }
            Err(GpuError::Unsupported(
                "libvulkan.so.1 could not be loaded".into(),
            ))
        }

        fn symbol<T>(&self, name: &str) -> Result<T> {
            let cname = CString::new(name).expect("static name");
            let ptr = unsafe { dlsym(self.0, cname.as_ptr()) };
            if ptr.is_null() {
                return Err(GpuError::Unsupported(format!(
                    "Vulkan loader is missing {name}"
                )));
            }
            // SAFETY: caller names the exact Vulkan signature for `name`.
            Ok(unsafe { std::mem::transmute_copy(&ptr) })
        }
    }

    impl Drop for Library {
        fn drop(&mut self) {
            unsafe { dlclose(self.0) };
        }
    }

    // ---- Vulkan types -------------------------------------------------

    type VkResult = i32;
    const VK_SUCCESS: VkResult = 0;

    type Instance = *mut c_void;
    type PhysicalDevice = *mut c_void;
    type Device = *mut c_void;
    type Queue = *mut c_void;
    type CommandBuffer = *mut c_void;
    /// Non-dispatchable handles are 64-bit values on every platform we target.
    type Handle = u64;
    const NULL_HANDLE: Handle = 0;

    type PfnVoid = Option<extern "C" fn()>;

    #[repr(C)]
    struct ApplicationInfo {
        s_type: u32,
        p_next: *const c_void,
        p_application_name: *const c_char,
        application_version: u32,
        p_engine_name: *const c_char,
        engine_version: u32,
        api_version: u32,
    }

    #[repr(C)]
    struct InstanceCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        p_application_info: *const ApplicationInfo,
        enabled_layer_count: u32,
        pp_enabled_layer_names: *const *const c_char,
        enabled_extension_count: u32,
        pp_enabled_extension_names: *const *const c_char,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct QueueFamilyProperties {
        queue_flags: u32,
        queue_count: u32,
        timestamp_valid_bits: u32,
        min_image_transfer_granularity: [u32; 3],
    }

    #[repr(C)]
    struct DeviceQueueCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        queue_family_index: u32,
        queue_count: u32,
        p_queue_priorities: *const f32,
    }

    #[repr(C)]
    struct DeviceCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        queue_create_info_count: u32,
        p_queue_create_infos: *const DeviceQueueCreateInfo,
        enabled_layer_count: u32,
        pp_enabled_layer_names: *const *const c_char,
        enabled_extension_count: u32,
        pp_enabled_extension_names: *const *const c_char,
        p_enabled_features: *const c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct MemoryRequirements {
        size: u64,
        alignment: u64,
        memory_type_bits: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MemoryType {
        property_flags: u32,
        heap_index: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MemoryHeap {
        size: u64,
        flags: u32,
        _pad: u32,
    }

    #[repr(C)]
    struct PhysicalDeviceMemoryProperties {
        memory_type_count: u32,
        memory_types: [MemoryType; 32],
        memory_heap_count: u32,
        _pad: u32,
        memory_heaps: [MemoryHeap; 16],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Extent3D {
        width: u32,
        height: u32,
        depth: u32,
    }

    #[repr(C)]
    struct ImageCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        image_type: u32,
        format: u32,
        extent: Extent3D,
        mip_levels: u32,
        array_layers: u32,
        samples: u32,
        tiling: u32,
        usage: u32,
        sharing_mode: u32,
        queue_family_index_count: u32,
        p_queue_family_indices: *const u32,
        initial_layout: u32,
    }

    #[repr(C)]
    struct BufferCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        size: u64,
        usage: u32,
        sharing_mode: u32,
        queue_family_index_count: u32,
        p_queue_family_indices: *const u32,
    }

    #[repr(C)]
    struct MemoryAllocateInfo {
        s_type: u32,
        p_next: *const c_void,
        allocation_size: u64,
        memory_type_index: u32,
    }

    #[repr(C)]
    struct CommandPoolCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        queue_family_index: u32,
    }

    #[repr(C)]
    struct CommandBufferAllocateInfo {
        s_type: u32,
        p_next: *const c_void,
        command_pool: Handle,
        level: u32,
        command_buffer_count: u32,
    }

    #[repr(C)]
    struct CommandBufferBeginInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        p_inheritance_info: *const c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ImageSubresourceRange {
        aspect_mask: u32,
        base_mip_level: u32,
        level_count: u32,
        base_array_layer: u32,
        layer_count: u32,
    }

    #[repr(C)]
    struct ImageMemoryBarrier {
        s_type: u32,
        p_next: *const c_void,
        src_access_mask: u32,
        dst_access_mask: u32,
        old_layout: u32,
        new_layout: u32,
        src_queue_family_index: u32,
        dst_queue_family_index: u32,
        image: Handle,
        subresource_range: ImageSubresourceRange,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ImageSubresourceLayers {
        aspect_mask: u32,
        mip_level: u32,
        base_array_layer: u32,
        layer_count: u32,
    }

    #[repr(C)]
    struct BufferImageCopy {
        buffer_offset: u64,
        buffer_row_length: u32,
        buffer_image_height: u32,
        image_subresource: ImageSubresourceLayers,
        image_offset: [i32; 3],
        image_extent: Extent3D,
    }

    #[repr(C)]
    struct SubmitInfo {
        s_type: u32,
        p_next: *const c_void,
        wait_semaphore_count: u32,
        p_wait_semaphores: *const Handle,
        p_wait_dst_stage_mask: *const u32,
        command_buffer_count: u32,
        p_command_buffers: *const CommandBuffer,
        signal_semaphore_count: u32,
        p_signal_semaphores: *const Handle,
    }

    #[repr(C)]
    struct FenceCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
    }

    // Structure types.
    const ST_APPLICATION_INFO: u32 = 0;
    const ST_INSTANCE_CREATE_INFO: u32 = 1;
    const ST_DEVICE_QUEUE_CREATE_INFO: u32 = 2;
    const ST_DEVICE_CREATE_INFO: u32 = 3;
    const ST_SUBMIT_INFO: u32 = 4;
    const ST_MEMORY_ALLOCATE_INFO: u32 = 5;
    const ST_FENCE_CREATE_INFO: u32 = 8;
    const ST_BUFFER_CREATE_INFO: u32 = 12;
    const ST_IMAGE_CREATE_INFO: u32 = 14;
    const ST_COMMAND_POOL_CREATE_INFO: u32 = 39;
    const ST_COMMAND_BUFFER_ALLOCATE_INFO: u32 = 40;
    const ST_COMMAND_BUFFER_BEGIN_INFO: u32 = 42;
    const ST_IMAGE_MEMORY_BARRIER: u32 = 45;

    // VkFormat: R8G8B8A8_UNORM = 37 (44 would be B8G8R8A8_UNORM).
    const FORMAT_R8G8B8A8_UNORM: u32 = 37;
    const IMAGE_TYPE_2D: u32 = 1;
    const IMAGE_TILING_OPTIMAL: u32 = 0;
    const SAMPLE_COUNT_1: u32 = 1;
    const SHARING_MODE_EXCLUSIVE: u32 = 0;
    const IMAGE_USAGE_TRANSFER_SRC: u32 = 0x1;
    const IMAGE_USAGE_TRANSFER_DST: u32 = 0x2;
    const BUFFER_USAGE_TRANSFER_DST: u32 = 0x2;
    const LAYOUT_UNDEFINED: u32 = 0;
    const LAYOUT_TRANSFER_SRC_OPTIMAL: u32 = 6;
    const LAYOUT_TRANSFER_DST_OPTIMAL: u32 = 7;
    const ACCESS_TRANSFER_READ: u32 = 0x800;
    const ACCESS_TRANSFER_WRITE: u32 = 0x1000;
    const STAGE_TOP_OF_PIPE: u32 = 0x1;
    const STAGE_TRANSFER: u32 = 0x1000;
    const ASPECT_COLOR: u32 = 0x1;
    const MEMORY_DEVICE_LOCAL: u32 = 0x1;
    const MEMORY_HOST_VISIBLE: u32 = 0x2;
    const MEMORY_HOST_COHERENT: u32 = 0x4;
    const QUEUE_FAMILY_IGNORED: u32 = u32::MAX;
    const COMMAND_POOL_RESET: u32 = 0x2;
    const COMMAND_BUFFER_LEVEL_PRIMARY: u32 = 0;
    const COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT: u32 = 0x1;

    fn check(function: &'static str, code: VkResult) -> Result<()> {
        if code == VK_SUCCESS {
            Ok(())
        } else {
            Err(GpuError::Vulkan { function, code })
        }
    }

    // ---- Function tables ----------------------------------------------

    type FnCreateInstance =
        extern "C" fn(*const InstanceCreateInfo, *const c_void, *mut Instance) -> VkResult;
    type FnGetInstanceProcAddr = extern "C" fn(Instance, *const c_char) -> PfnVoid;
    type FnGetDeviceProcAddr = extern "C" fn(Device, *const c_char) -> PfnVoid;
    type FnDestroyInstance = extern "C" fn(Instance, *const c_void);
    type FnEnumeratePhysicalDevices =
        extern "C" fn(Instance, *mut u32, *mut PhysicalDevice) -> VkResult;
    type FnGetPhysicalDeviceProperties = extern "C" fn(PhysicalDevice, *mut u8);
    type FnGetQueueFamilyProperties =
        extern "C" fn(PhysicalDevice, *mut u32, *mut QueueFamilyProperties);
    type FnGetMemoryProperties = extern "C" fn(PhysicalDevice, *mut PhysicalDeviceMemoryProperties);
    type FnCreateDevice = extern "C" fn(
        PhysicalDevice,
        *const DeviceCreateInfo,
        *const c_void,
        *mut Device,
    ) -> VkResult;
    type FnDestroyDevice = extern "C" fn(Device, *const c_void);
    type FnGetDeviceQueue = extern "C" fn(Device, u32, u32, *mut Queue);
    type FnDeviceWaitIdle = extern "C" fn(Device) -> VkResult;
    type FnCreateImage =
        extern "C" fn(Device, *const ImageCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnDestroyImage = extern "C" fn(Device, Handle, *const c_void);
    type FnGetImageMemoryRequirements = extern "C" fn(Device, Handle, *mut MemoryRequirements);
    type FnCreateBuffer =
        extern "C" fn(Device, *const BufferCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnDestroyBuffer = extern "C" fn(Device, Handle, *const c_void);
    type FnGetBufferMemoryRequirements = extern "C" fn(Device, Handle, *mut MemoryRequirements);
    type FnAllocateMemory =
        extern "C" fn(Device, *const MemoryAllocateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnFreeMemory = extern "C" fn(Device, Handle, *const c_void);
    type FnBindImageMemory = extern "C" fn(Device, Handle, Handle, u64) -> VkResult;
    type FnBindBufferMemory = extern "C" fn(Device, Handle, Handle, u64) -> VkResult;
    type FnMapMemory = extern "C" fn(Device, Handle, u64, u64, u32, *mut *mut c_void) -> VkResult;
    type FnUnmapMemory = extern "C" fn(Device, Handle);
    type FnCreateCommandPool =
        extern "C" fn(Device, *const CommandPoolCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnDestroyCommandPool = extern "C" fn(Device, Handle, *const c_void);
    type FnAllocateCommandBuffers =
        extern "C" fn(Device, *const CommandBufferAllocateInfo, *mut CommandBuffer) -> VkResult;
    type FnBeginCommandBuffer =
        extern "C" fn(CommandBuffer, *const CommandBufferBeginInfo) -> VkResult;
    type FnEndCommandBuffer = extern "C" fn(CommandBuffer) -> VkResult;
    type FnCmdPipelineBarrier = extern "C" fn(
        CommandBuffer,
        u32,
        u32,
        u32,
        u32,
        *const c_void,
        u32,
        *const c_void,
        u32,
        *const ImageMemoryBarrier,
    );
    type FnCmdClearColorImage = extern "C" fn(
        CommandBuffer,
        Handle,
        u32,
        *const [f32; 4],
        u32,
        *const ImageSubresourceRange,
    );
    type FnCmdCopyImageToBuffer =
        extern "C" fn(CommandBuffer, Handle, u32, Handle, u32, *const BufferImageCopy);
    type FnCreateFence =
        extern "C" fn(Device, *const FenceCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnDestroyFence = extern "C" fn(Device, Handle, *const c_void);
    type FnQueueSubmit = extern "C" fn(Queue, u32, *const SubmitInfo, Handle) -> VkResult;
    type FnWaitForFences = extern "C" fn(Device, u32, *const Handle, u32, u64) -> VkResult;

    struct InstanceFns {
        destroy_instance: FnDestroyInstance,
        enumerate_physical_devices: FnEnumeratePhysicalDevices,
        get_properties: FnGetPhysicalDeviceProperties,
        get_queue_families: FnGetQueueFamilyProperties,
        get_memory_properties: FnGetMemoryProperties,
        create_device: FnCreateDevice,
        get_device_proc_addr: FnGetDeviceProcAddr,
    }

    struct DeviceFns {
        destroy_device: FnDestroyDevice,
        get_device_queue: FnGetDeviceQueue,
        device_wait_idle: FnDeviceWaitIdle,
        create_image: FnCreateImage,
        destroy_image: FnDestroyImage,
        get_image_memory_requirements: FnGetImageMemoryRequirements,
        create_buffer: FnCreateBuffer,
        destroy_buffer: FnDestroyBuffer,
        get_buffer_memory_requirements: FnGetBufferMemoryRequirements,
        allocate_memory: FnAllocateMemory,
        free_memory: FnFreeMemory,
        bind_image_memory: FnBindImageMemory,
        bind_buffer_memory: FnBindBufferMemory,
        map_memory: FnMapMemory,
        unmap_memory: FnUnmapMemory,
        create_command_pool: FnCreateCommandPool,
        destroy_command_pool: FnDestroyCommandPool,
        allocate_command_buffers: FnAllocateCommandBuffers,
        begin_command_buffer: FnBeginCommandBuffer,
        end_command_buffer: FnEndCommandBuffer,
        cmd_pipeline_barrier: FnCmdPipelineBarrier,
        cmd_clear_color_image: FnCmdClearColorImage,
        cmd_copy_image_to_buffer: FnCmdCopyImageToBuffer,
        create_fence: FnCreateFence,
        destroy_fence: FnDestroyFence,
        queue_submit: FnQueueSubmit,
        wait_for_fences: FnWaitForFences,
    }

    fn instance_fn<T>(get: FnGetInstanceProcAddr, instance: Instance, name: &str) -> Result<T> {
        let cname = CString::new(name).expect("static name");
        match get(instance, cname.as_ptr()) {
            Some(f) => Ok(unsafe { std::mem::transmute_copy(&f) }),
            None => Err(GpuError::Unsupported(format!(
                "Vulkan instance is missing {name}"
            ))),
        }
    }

    fn device_fn<T>(get: FnGetDeviceProcAddr, device: Device, name: &str) -> Result<T> {
        let cname = CString::new(name).expect("static name");
        match get(device, cname.as_ptr()) {
            Some(f) => Ok(unsafe { std::mem::transmute_copy(&f) }),
            None => Err(GpuError::Unsupported(format!(
                "Vulkan device is missing {name}"
            ))),
        }
    }

    /// Owns the loader library and instance; destroys both on drop.
    struct Context {
        // Field order matters for drop: instance before library.
        instance: Instance,
        fns: InstanceFns,
        _library: Library,
    }

    impl Drop for Context {
        fn drop(&mut self) {
            if !self.instance.is_null() {
                (self.fns.destroy_instance)(self.instance, ptr::null());
            }
        }
    }

    fn create_context() -> Result<Context> {
        let library = Library::open()?;
        let create_instance: FnCreateInstance = library.symbol("vkCreateInstance")?;
        let get_instance_proc: FnGetInstanceProcAddr = library.symbol("vkGetInstanceProcAddr")?;

        let app_name = CString::new("Unify Explorer").expect("static name");
        let engine_name = CString::new("Unify Engine").expect("static name");
        let app = ApplicationInfo {
            s_type: ST_APPLICATION_INFO,
            p_next: ptr::null(),
            p_application_name: app_name.as_ptr(),
            application_version: 1,
            p_engine_name: engine_name.as_ptr(),
            engine_version: 1,
            api_version: (1 << 22), // Vulkan 1.0: everything here is core 1.0.
        };
        let info = InstanceCreateInfo {
            s_type: ST_INSTANCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            p_application_info: &app,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: 0,
            pp_enabled_extension_names: ptr::null(),
        };
        let mut instance: Instance = ptr::null_mut();
        let code = create_instance(&info, ptr::null(), &mut instance);
        if code != VK_SUCCESS {
            return Err(GpuError::Unsupported(format!(
                "vkCreateInstance returned VkResult {code} (no usable ICD?)"
            )));
        }

        let fns = InstanceFns {
            destroy_instance: instance_fn(get_instance_proc, instance, "vkDestroyInstance")?,
            enumerate_physical_devices: instance_fn(
                get_instance_proc,
                instance,
                "vkEnumeratePhysicalDevices",
            )?,
            get_properties: instance_fn(
                get_instance_proc,
                instance,
                "vkGetPhysicalDeviceProperties",
            )?,
            get_queue_families: instance_fn(
                get_instance_proc,
                instance,
                "vkGetPhysicalDeviceQueueFamilyProperties",
            )?,
            get_memory_properties: instance_fn(
                get_instance_proc,
                instance,
                "vkGetPhysicalDeviceMemoryProperties",
            )?,
            create_device: instance_fn(get_instance_proc, instance, "vkCreateDevice")?,
            get_device_proc_addr: instance_fn(get_instance_proc, instance, "vkGetDeviceProcAddr")?,
        };
        Ok(Context {
            instance,
            fns,
            _library: library,
        })
    }

    struct Physical {
        handle: PhysicalDevice,
        info: DeviceInfo,
    }

    fn enumerate(ctx: &Context) -> Result<Vec<Physical>> {
        let mut count: u32 = 0;
        check(
            "vkEnumeratePhysicalDevices",
            (ctx.fns.enumerate_physical_devices)(ctx.instance, &mut count, ptr::null_mut()),
        )?;
        if count == 0 {
            return Err(GpuError::Unsupported(
                "Vulkan loader reports no physical devices".into(),
            ));
        }
        let mut handles = vec![ptr::null_mut(); count as usize];
        check(
            "vkEnumeratePhysicalDevices",
            (ctx.fns.enumerate_physical_devices)(ctx.instance, &mut count, handles.as_mut_ptr()),
        )?;
        handles.truncate(count as usize);

        let mut devices = Vec::new();
        for handle in handles {
            // VkPhysicalDeviceProperties is ~1 KiB (limits + sparse props);
            // only the head is read: apiVersion, driverVersion, vendorID,
            // deviceID, deviceType (5 x u32), then deviceName[256].
            let mut props = [0u64; 512];
            (ctx.fns.get_properties)(handle, props.as_mut_ptr() as *mut u8);
            let words = unsafe { &*(props.as_ptr() as *const [u32; 5]) };
            let name_bytes =
                unsafe { &*((props.as_ptr() as *const u8).add(20) as *const [u8; 256]) };
            let name_len = name_bytes.iter().position(|&b| b == 0).unwrap_or(256);
            let name = String::from_utf8_lossy(&name_bytes[..name_len]).into_owned();

            let mut family_count: u32 = 0;
            (ctx.fns.get_queue_families)(handle, &mut family_count, ptr::null_mut());
            let mut families = vec![
                QueueFamilyProperties {
                    queue_flags: 0,
                    queue_count: 0,
                    timestamp_valid_bits: 0,
                    min_image_transfer_granularity: [0; 3],
                };
                family_count as usize
            ];
            if family_count > 0 {
                (ctx.fns.get_queue_families)(handle, &mut family_count, families.as_mut_ptr());
                families.truncate(family_count as usize);
            }
            let queue_families = families
                .iter()
                .enumerate()
                .map(|(i, f)| QueueFamilyInfo {
                    index: i as u32,
                    flags: f.queue_flags,
                    queue_count: f.queue_count,
                })
                .collect();

            devices.push(Physical {
                handle,
                info: DeviceInfo {
                    name,
                    vendor_id: words[2],
                    device_id: words[3],
                    device_type: words[4],
                    api_version: words[0],
                    queue_families,
                },
            });
        }
        Ok(devices)
    }

    pub fn probe() -> Result<Vec<DeviceInfo>> {
        let ctx = create_context()?;
        Ok(enumerate(&ctx)?.into_iter().map(|p| p.info).collect())
    }

    /// Logical device plus every resource the clear creates; all are
    /// destroyed in reverse order on drop, including on error paths.
    struct DeviceContext {
        device: Device,
        fns: DeviceFns,
        image: Handle,
        image_memory: Handle,
        buffer: Handle,
        buffer_memory: Handle,
        command_pool: Handle,
        fence: Handle,
    }

    impl Drop for DeviceContext {
        fn drop(&mut self) {
            if !self.device.is_null() {
                (self.fns.device_wait_idle)(self.device);
                if self.fence != NULL_HANDLE {
                    (self.fns.destroy_fence)(self.device, self.fence, ptr::null());
                }
                if self.command_pool != NULL_HANDLE {
                    (self.fns.destroy_command_pool)(self.device, self.command_pool, ptr::null());
                }
                if self.buffer != NULL_HANDLE {
                    (self.fns.destroy_buffer)(self.device, self.buffer, ptr::null());
                }
                if self.buffer_memory != NULL_HANDLE {
                    (self.fns.free_memory)(self.device, self.buffer_memory, ptr::null());
                }
                if self.image != NULL_HANDLE {
                    (self.fns.destroy_image)(self.device, self.image, ptr::null());
                }
                if self.image_memory != NULL_HANDLE {
                    (self.fns.free_memory)(self.device, self.image_memory, ptr::null());
                }
                (self.fns.destroy_device)(self.device, ptr::null());
            }
        }
    }

    fn load_device_fns(ctx: &Context, device: Device) -> Result<DeviceFns> {
        let get = ctx.fns.get_device_proc_addr;
        Ok(DeviceFns {
            destroy_device: device_fn(get, device, "vkDestroyDevice")?,
            get_device_queue: device_fn(get, device, "vkGetDeviceQueue")?,
            device_wait_idle: device_fn(get, device, "vkDeviceWaitIdle")?,
            create_image: device_fn(get, device, "vkCreateImage")?,
            destroy_image: device_fn(get, device, "vkDestroyImage")?,
            get_image_memory_requirements: device_fn(get, device, "vkGetImageMemoryRequirements")?,
            create_buffer: device_fn(get, device, "vkCreateBuffer")?,
            destroy_buffer: device_fn(get, device, "vkDestroyBuffer")?,
            get_buffer_memory_requirements: device_fn(
                get,
                device,
                "vkGetBufferMemoryRequirements",
            )?,
            allocate_memory: device_fn(get, device, "vkAllocateMemory")?,
            free_memory: device_fn(get, device, "vkFreeMemory")?,
            bind_image_memory: device_fn(get, device, "vkBindImageMemory")?,
            bind_buffer_memory: device_fn(get, device, "vkBindBufferMemory")?,
            map_memory: device_fn(get, device, "vkMapMemory")?,
            unmap_memory: device_fn(get, device, "vkUnmapMemory")?,
            create_command_pool: device_fn(get, device, "vkCreateCommandPool")?,
            destroy_command_pool: device_fn(get, device, "vkDestroyCommandPool")?,
            allocate_command_buffers: device_fn(get, device, "vkAllocateCommandBuffers")?,
            begin_command_buffer: device_fn(get, device, "vkBeginCommandBuffer")?,
            end_command_buffer: device_fn(get, device, "vkEndCommandBuffer")?,
            cmd_pipeline_barrier: device_fn(get, device, "vkCmdPipelineBarrier")?,
            cmd_clear_color_image: device_fn(get, device, "vkCmdClearColorImage")?,
            cmd_copy_image_to_buffer: device_fn(get, device, "vkCmdCopyImageToBuffer")?,
            create_fence: device_fn(get, device, "vkCreateFence")?,
            destroy_fence: device_fn(get, device, "vkDestroyFence")?,
            queue_submit: device_fn(get, device, "vkQueueSubmit")?,
            wait_for_fences: device_fn(get, device, "vkWaitForFences")?,
        })
    }

    fn find_memory_type(
        props: &PhysicalDeviceMemoryProperties,
        type_bits: u32,
        required: u32,
        preferred: u32,
    ) -> Option<u32> {
        let count = (props.memory_type_count as usize).min(32);
        let mut fallback = None;
        for i in 0..count {
            if type_bits & (1u32 << i) == 0 {
                continue;
            }
            let flags = props.memory_types[i].property_flags;
            if flags & required != required {
                continue;
            }
            if flags & preferred == preferred {
                return Some(i as u32);
            }
            fallback.get_or_insert(i as u32);
        }
        fallback
    }

    pub fn clear_offscreen(width: u32, height: u32, color: [f32; 4]) -> Result<ClearResult> {
        let ctx = create_context()?;
        let devices = enumerate(&ctx)?;
        let physical = devices
            .iter()
            .find(|p| p.info.transfer_queue_family().is_some())
            .ok_or_else(|| GpuError::Unsupported("no Vulkan device has a transfer queue".into()))?;
        let queue_family = physical
            .info
            .transfer_queue_family()
            .expect("checked above");
        let device_name = physical.info.name.clone();

        // Logical device with one queue.
        let priority: f32 = 1.0;
        let queue_info = DeviceQueueCreateInfo {
            s_type: ST_DEVICE_QUEUE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            queue_family_index: queue_family,
            queue_count: 1,
            p_queue_priorities: &priority,
        };
        let device_info = DeviceCreateInfo {
            s_type: ST_DEVICE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            queue_create_info_count: 1,
            p_queue_create_infos: &queue_info,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: 0,
            pp_enabled_extension_names: ptr::null(),
            p_enabled_features: ptr::null(),
        };
        let mut device: Device = ptr::null_mut();
        check(
            "vkCreateDevice",
            (ctx.fns.create_device)(physical.handle, &device_info, ptr::null(), &mut device),
        )?;
        let fns = load_device_fns(&ctx, device)?;
        let mut dev = DeviceContext {
            device,
            fns,
            image: NULL_HANDLE,
            image_memory: NULL_HANDLE,
            buffer: NULL_HANDLE,
            buffer_memory: NULL_HANDLE,
            command_pool: NULL_HANDLE,
            fence: NULL_HANDLE,
        };
        let fns = &dev.fns;

        let mut queue: Queue = ptr::null_mut();
        (fns.get_device_queue)(device, queue_family, 0, &mut queue);

        let mut memory_props = PhysicalDeviceMemoryProperties {
            memory_type_count: 0,
            memory_types: [MemoryType {
                property_flags: 0,
                heap_index: 0,
            }; 32],
            memory_heap_count: 0,
            _pad: 0,
            memory_heaps: [MemoryHeap {
                size: 0,
                flags: 0,
                _pad: 0,
            }; 16],
        };
        (ctx.fns.get_memory_properties)(physical.handle, &mut memory_props);

        // Offscreen image, cleared without a render pass.
        let image_info = ImageCreateInfo {
            s_type: ST_IMAGE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            image_type: IMAGE_TYPE_2D,
            format: FORMAT_R8G8B8A8_UNORM,
            extent: Extent3D {
                width,
                height,
                depth: 1,
            },
            mip_levels: 1,
            array_layers: 1,
            samples: SAMPLE_COUNT_1,
            tiling: IMAGE_TILING_OPTIMAL,
            usage: IMAGE_USAGE_TRANSFER_SRC | IMAGE_USAGE_TRANSFER_DST,
            sharing_mode: SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
            initial_layout: LAYOUT_UNDEFINED,
        };
        check(
            "vkCreateImage",
            (fns.create_image)(device, &image_info, ptr::null(), &mut dev.image),
        )?;
        let mut image_reqs = MemoryRequirements::default();
        (fns.get_image_memory_requirements)(device, dev.image, &mut image_reqs);
        let image_type = find_memory_type(
            &memory_props,
            image_reqs.memory_type_bits,
            0,
            MEMORY_DEVICE_LOCAL,
        )
        .ok_or_else(|| GpuError::Unsupported("no memory type for the image".into()))?;
        let alloc = MemoryAllocateInfo {
            s_type: ST_MEMORY_ALLOCATE_INFO,
            p_next: ptr::null(),
            allocation_size: image_reqs.size,
            memory_type_index: image_type,
        };
        check(
            "vkAllocateMemory",
            (fns.allocate_memory)(device, &alloc, ptr::null(), &mut dev.image_memory),
        )?;
        check(
            "vkBindImageMemory",
            (fns.bind_image_memory)(device, dev.image, dev.image_memory, 0),
        )?;

        // Host-visible staging buffer for readback.
        let buffer_size = u64::from(width) * u64::from(height) * 4;
        let buffer_info = BufferCreateInfo {
            s_type: ST_BUFFER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            size: buffer_size,
            usage: BUFFER_USAGE_TRANSFER_DST,
            sharing_mode: SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
        };
        check(
            "vkCreateBuffer",
            (fns.create_buffer)(device, &buffer_info, ptr::null(), &mut dev.buffer),
        )?;
        let mut buffer_reqs = MemoryRequirements::default();
        (fns.get_buffer_memory_requirements)(device, dev.buffer, &mut buffer_reqs);
        let buffer_type = find_memory_type(
            &memory_props,
            buffer_reqs.memory_type_bits,
            MEMORY_HOST_VISIBLE,
            MEMORY_HOST_COHERENT,
        )
        .ok_or_else(|| GpuError::Unsupported("no host-visible memory type for readback".into()))?;
        let alloc = MemoryAllocateInfo {
            s_type: ST_MEMORY_ALLOCATE_INFO,
            p_next: ptr::null(),
            allocation_size: buffer_reqs.size,
            memory_type_index: buffer_type,
        };
        check(
            "vkAllocateMemory",
            (fns.allocate_memory)(device, &alloc, ptr::null(), &mut dev.buffer_memory),
        )?;
        check(
            "vkBindBufferMemory",
            (fns.bind_buffer_memory)(device, dev.buffer, dev.buffer_memory, 0),
        )?;

        // Command pool + one primary command buffer.
        let pool_info = CommandPoolCreateInfo {
            s_type: ST_COMMAND_POOL_CREATE_INFO,
            p_next: ptr::null(),
            flags: COMMAND_POOL_RESET,
            queue_family_index: queue_family,
        };
        check(
            "vkCreateCommandPool",
            (fns.create_command_pool)(device, &pool_info, ptr::null(), &mut dev.command_pool),
        )?;
        let cmd_alloc = CommandBufferAllocateInfo {
            s_type: ST_COMMAND_BUFFER_ALLOCATE_INFO,
            p_next: ptr::null(),
            command_pool: dev.command_pool,
            level: COMMAND_BUFFER_LEVEL_PRIMARY,
            command_buffer_count: 1,
        };
        let mut cmd: CommandBuffer = ptr::null_mut();
        check(
            "vkAllocateCommandBuffers",
            (fns.allocate_command_buffers)(device, &cmd_alloc, &mut cmd),
        )?;

        let begin = CommandBufferBeginInfo {
            s_type: ST_COMMAND_BUFFER_BEGIN_INFO,
            p_next: ptr::null(),
            flags: COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT,
            p_inheritance_info: ptr::null(),
        };
        check(
            "vkBeginCommandBuffer",
            (fns.begin_command_buffer)(cmd, &begin),
        )?;

        let range = ImageSubresourceRange {
            aspect_mask: ASPECT_COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        let barrier = |old: u32, new: u32, src: u32, dst: u32| ImageMemoryBarrier {
            s_type: ST_IMAGE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: src,
            dst_access_mask: dst,
            old_layout: old,
            new_layout: new,
            src_queue_family_index: QUEUE_FAMILY_IGNORED,
            dst_queue_family_index: QUEUE_FAMILY_IGNORED,
            image: dev.image,
            subresource_range: range,
        };

        // UNDEFINED -> TRANSFER_DST, clear, -> TRANSFER_SRC, copy out.
        let to_dst = barrier(
            LAYOUT_UNDEFINED,
            LAYOUT_TRANSFER_DST_OPTIMAL,
            0,
            ACCESS_TRANSFER_WRITE,
        );
        (fns.cmd_pipeline_barrier)(
            cmd,
            STAGE_TOP_OF_PIPE,
            STAGE_TRANSFER,
            0,
            0,
            ptr::null(),
            0,
            ptr::null(),
            1,
            &to_dst,
        );
        (fns.cmd_clear_color_image)(
            cmd,
            dev.image,
            LAYOUT_TRANSFER_DST_OPTIMAL,
            &color,
            1,
            &range,
        );
        let to_src = barrier(
            LAYOUT_TRANSFER_DST_OPTIMAL,
            LAYOUT_TRANSFER_SRC_OPTIMAL,
            ACCESS_TRANSFER_WRITE,
            ACCESS_TRANSFER_READ,
        );
        (fns.cmd_pipeline_barrier)(
            cmd,
            STAGE_TRANSFER,
            STAGE_TRANSFER,
            0,
            0,
            ptr::null(),
            0,
            ptr::null(),
            1,
            &to_src,
        );
        let copy = BufferImageCopy {
            buffer_offset: 0,
            buffer_row_length: 0, // tightly packed
            buffer_image_height: 0,
            image_subresource: ImageSubresourceLayers {
                aspect_mask: ASPECT_COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            image_offset: [0, 0, 0],
            image_extent: Extent3D {
                width,
                height,
                depth: 1,
            },
        };
        (fns.cmd_copy_image_to_buffer)(
            cmd,
            dev.image,
            LAYOUT_TRANSFER_SRC_OPTIMAL,
            dev.buffer,
            1,
            &copy,
        );
        check("vkEndCommandBuffer", (fns.end_command_buffer)(cmd))?;

        // Submit and wait on a fence.
        let fence_info = FenceCreateInfo {
            s_type: ST_FENCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
        };
        check(
            "vkCreateFence",
            (fns.create_fence)(device, &fence_info, ptr::null(), &mut dev.fence),
        )?;
        let submit = SubmitInfo {
            s_type: ST_SUBMIT_INFO,
            p_next: ptr::null(),
            wait_semaphore_count: 0,
            p_wait_semaphores: ptr::null(),
            p_wait_dst_stage_mask: ptr::null(),
            command_buffer_count: 1,
            p_command_buffers: &cmd,
            signal_semaphore_count: 0,
            p_signal_semaphores: ptr::null(),
        };
        check(
            "vkQueueSubmit",
            (fns.queue_submit)(queue, 1, &submit, dev.fence),
        )?;
        check(
            "vkWaitForFences",
            (fns.wait_for_fences)(device, 1, &dev.fence, 1, u64::MAX),
        )?;

        // Map the staging buffer and copy pixels out. If the memory type
        // is host-visible but not coherent, the fence wait plus map is
        // still correct on lavapipe; a production path would invalidate.
        let mut mapped: *mut c_void = ptr::null_mut();
        check(
            "vkMapMemory",
            (fns.map_memory)(device, dev.buffer_memory, 0, buffer_size, 0, &mut mapped),
        )?;
        let bytes =
            unsafe { std::slice::from_raw_parts(mapped as *const u8, buffer_size as usize) };
        let pixels: Vec<[u8; 4]> = bytes
            .chunks_exact(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect();
        (fns.unmap_memory)(device, dev.buffer_memory);

        Ok(ClearResult {
            device_name,
            width,
            height,
            pixels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_display_is_plain() {
        assert_eq!(
            GpuError::Unsupported("no loader".into()).to_string(),
            "Vulkan unsupported: no loader"
        );
        assert_eq!(
            GpuError::Vulkan {
                function: "vkCreateDevice",
                code: -3
            }
            .to_string(),
            "vkCreateDevice failed with VkResult -3"
        );
    }

    #[test]
    fn invalid_dimensions_rejected_before_touching_vulkan() {
        assert!(matches!(
            clear_offscreen(0, 4, [0.0; 4]),
            Err(GpuError::InvalidInput(_))
        ));
        assert!(matches!(
            clear_offscreen(4, 0, [0.0; 4]),
            Err(GpuError::InvalidInput(_))
        ));
        assert!(matches!(
            clear_offscreen(100_000, 4, [0.0; 4]),
            Err(GpuError::InvalidInput(_))
        ));
    }

    #[test]
    fn probe_is_graceful_without_gpu() {
        match probe() {
            Ok(devices) => {
                assert!(!devices.is_empty());
                for device in &devices {
                    assert!(!device.name.is_empty(), "device should report a name");
                    eprintln!(
                        "vulkan device: {} (type {}, api {:#x}, {} queue families)",
                        device.name,
                        device.device_type,
                        device.api_version,
                        device.queue_families.len()
                    );
                }
            }
            Err(GpuError::Unsupported(why)) => {
                eprintln!("skipping GPU assertions: {why}");
            }
            Err(other) => panic!("probe should only fail as Unsupported, got {other}"),
        }
    }

    #[test]
    fn clear_offscreen_readback_matches_color() {
        // Distinct per-channel values catch channel-order and stride bugs.
        let color = [0.25, 0.5, 0.75, 1.0];
        match clear_offscreen(16, 8, color) {
            Ok(result) => {
                eprintln!("cleared 16x8 on {}", result.device_name);
                assert_eq!(result.width, 16);
                assert_eq!(result.height, 8);
                assert_eq!(result.pixels.len(), 16 * 8);
                let expected = [64u8, 128, 191, 255];
                for (i, pixel) in result.pixels.iter().enumerate() {
                    for ch in 0..4 {
                        let diff = (i32::from(pixel[ch]) - i32::from(expected[ch])).abs();
                        assert!(
                            diff <= 1,
                            "pixel {i} channel {ch}: got {}, expected ~{}",
                            pixel[ch],
                            expected[ch]
                        );
                    }
                }
            }
            Err(GpuError::Unsupported(why)) => {
                eprintln!("skipping GPU clear assertions: {why}");
            }
            Err(other) => panic!("clear should succeed or be Unsupported, got {other}"),
        }
    }

    #[test]
    fn clear_offscreen_single_pixel() {
        match clear_offscreen(1, 1, [1.0, 0.0, 0.0, 1.0]) {
            Ok(result) => assert_eq!(result.pixels, vec![[255, 0, 0, 255]]),
            Err(GpuError::Unsupported(why)) => {
                eprintln!("skipping GPU clear assertions: {why}");
            }
            Err(other) => panic!("clear should succeed or be Unsupported, got {other}"),
        }
    }
}
