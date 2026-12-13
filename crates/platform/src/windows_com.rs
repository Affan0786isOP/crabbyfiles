//! Windows shell COM handlers, shipped as `crabby_shell.dll`.
//!
//! Explorer thumbnail providers and preview handlers are in-proc
//! COM servers: they must live in a DLL beside the exe, not in
//! the main executable. The `crabby-shell-dll` cdylib crate
//! (`crates/shell-dll`) re-exports `DllGetClassObject` /
//! `DllCanUnloadNow` / `DllRegisterServer` /
//! `DllUnregisterServer` from here and registers the image
//! decoder (from the `render` crate) that `GetThumbnail` uses,
//! so this crate keeps its no-dependencies layering: `platform`
//! knows COM + `HBITMAP`, the DLL crate knows image decoding.
//!
//! Status: the thumbnail provider is implemented (read the
//! `IStream`, decode, scale to fit, `CreateDIBSection` 32bpp
//! top-down premultiplied BGRA, `WTSAT_ARGB`). The preview
//! handler object is still `E_NOTIMPL` on create. Everything
//! here is type-checked for `x86_64-pc-windows-gnu` and the
//! pure parts (vtables, refcounting, stream reading, pixel
//! conversion) are unit-tested on any OS, but this code has
//! **never run on real Windows**; the IIDs below should still
//! be verified against the Windows SDK headers
//! (`thumbcache.h`, `shobjidl_core.h`) on a Windows box.
//!
//! Registration (CLSID keys, `SystemFileAssociations` ShellEx
//! entries, PreviewHandlers list) is the per-user plan in
//! [`super::shell::windows_registry_plan`], written either by
//! the app (Settings → System / `--register-shell`) or by
//! `DllRegisterServer` (`regsvr32 crabby_shell.dll`, still
//! per-user `HKCU`, no admin needed). Explorer ignores the
//! registration while the DLL is missing beside the exe, and
//! the Settings toggle is disabled in that case.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

pub type HResult = i32;
pub const S_OK: HResult = 0;
pub const S_FALSE: HResult = 1;
pub const E_NOINTERFACE: HResult = 0x8000_4002u32 as i32;
pub const E_NOTIMPL: HResult = 0x8000_4001u32 as i32;
pub const E_POINTER: HResult = 0x8000_4003u32 as i32;
pub const E_FAIL: HResult = 0x8000_4005u32 as i32;
pub const E_INVALIDARG: HResult = 0x8007_0057u32 as i32;
pub const CLASS_E_CLASSNOTAVAILABLE: HResult = 0x8004_0111u32 as i32;

/// Decoded thumbnail pixels handed from the DLL crate's decoder
/// to `GetThumbnail`: straight-alpha ARGB8888 (`0xAARRGGBB`),
/// row-major, already scaled to fit within `cx` x `cx`.
pub struct ThumbnailPixels {
    pub width: u32,
    pub height: u32,
    pub argb: Vec<u32>,
}

/// Image decoder injected by the `crabby-shell-dll` crate
/// (backed by `render::image::decode_image` + `Image::thumbnail`).
/// `cx` is the requested maximum thumbnail dimension in pixels.
/// Returns `None` for undecodable input, which `GetThumbnail`
/// reports as `E_FAIL` so Explorer falls back to its own handler.
pub type ThumbnailDecoder = fn(&[u8], u32) -> Option<ThumbnailPixels>;

static THUMBNAIL_DECODER: OnceLock<ThumbnailDecoder> = OnceLock::new();

/// Register the thumbnail decoder. Called by the DLL crate from
/// its `DllGetClassObject` / `DllRegisterServer` entry points,
/// before Explorer can create a provider. First call wins;
/// later calls are no-ops. Without a decoder, `GetThumbnail`
/// returns `E_NOTIMPL` (e.g. if this module is ever linked
/// into the exe without the DLL crate).
pub fn set_thumbnail_decoder(decoder: ThumbnailDecoder) {
    let _ = THUMBNAIL_DECODER.set(decoder);
}

/// Straight-alpha ARGB8888 -> premultiplied BGRA bytes, the
/// memory layout of a 32bpp `CreateDIBSection` bitmap reported
/// as `WTSAT_ARGB`.
pub fn premultiplied_bgra(argb: u32) -> [u8; 4] {
    let a = (argb >> 24) & 0xff;
    let premul = |c: u32| ((c * a + 127) / 255) as u8;
    [
        premul(argb & 0xff),
        premul((argb >> 8) & 0xff),
        premul((argb >> 16) & 0xff),
        a as u8,
    ]
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl Guid {
    pub const fn new(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> Self {
        Self {
            data1: d1,
            data2: d2,
            data3: d3,
            data4: d4,
        }
    }
}

/// IID_IUnknown.
pub const IID_IUNKNOWN: Guid = Guid::new(
    0x0000_0000,
    0x0000,
    0x0000,
    [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
/// IID_IClassFactory.
pub const IID_ICLASS_FACTORY: Guid = Guid::new(
    0x0000_0001,
    0x0000,
    0x0000,
    [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
/// IID_IThumbnailProvider (thumbcache.h) — verify against SDK.
pub const IID_ITHUMBNAIL_PROVIDER: Guid = Guid::new(
    0xE357_FCCD,
    0xA995,
    0x4576,
    [0xB0, 0x1F, 0x23, 0x46, 0x30, 0x15, 0x4E, 0x2C],
);
/// IID_IInitializeWithStream (shobjidl_core.h) — verify vs SDK.
pub const IID_IINITIALIZE_WITH_STREAM: Guid = Guid::new(
    0xB824_B49D,
    0x22AC,
    0x4161,
    [0xAC, 0x8A, 0x99, 0x16, 0xE8, 0xFA, 0x3F, 0x7F],
);
/// IID_IPreviewHandler (shobjidl_core.h) — verify against SDK.
pub const IID_IPREVIEW_HANDLER: Guid = Guid::new(
    0x8895_B1C6,
    0xB41F,
    0x4C1C,
    [0xA5, 0x62, 0x0D, 0x56, 0x42, 0x50, 0x83, 0x6F],
);
/// CLSID of our thumbnail provider (must match
/// `shell::THUMBNAIL_CLSID`).
pub const CLSID_THUMBNAIL: Guid = Guid::new(
    0x7E3A_9C41,
    0x5B2D,
    0x4F08,
    [0xA6, 0xE1, 0x9D, 0x2C, 0x4B, 0x8F, 0x10, 0x57],
);
/// CLSID of our preview handler (must match `shell::PREVIEW_CLSID`).
pub const CLSID_PREVIEW: Guid = Guid::new(
    0x7E3A_9C42,
    0x5B2D,
    0x4F08,
    [0xA6, 0xE1, 0x9D, 0x2C, 0x4B, 0x8F, 0x10, 0x57],
);

/// WTS_ALPHATYPE values for `GetThumbnail`.
pub const WTSAT_UNKNOWN: u32 = 0;
pub const WTSAT_RGB: u32 = 1;
pub const WTSAT_ARGB: u32 = 2;

type QueryInterfaceFn =
    unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult;
type AddRefFn = unsafe extern "system" fn(*mut c_void) -> u32;
type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
pub struct IUnknownVtbl {
    pub query_interface: QueryInterfaceFn,
    pub add_ref: AddRefFn,
    pub release: ReleaseFn,
}

/// IThumbnailProvider vtable: IUnknown + GetThumbnail.
/// `phbmp` receives an HBITMAP the caller owns; `pdw_alpha`
/// receives a WTS_ALPHATYPE.
#[repr(C)]
pub struct IThumbnailProviderVtbl {
    pub base: IUnknownVtbl,
    pub get_thumbnail: unsafe extern "system" fn(*mut c_void, u32, *mut isize, *mut u32) -> HResult,
}

/// IInitializeWithStream vtable: IUnknown + Initialize.
/// Explorer hands the provider an IStream over the file so
/// handlers never need the path (works for cloud placeholders).
#[repr(C)]
pub struct IInitializeWithStreamVtbl {
    pub base: IUnknownVtbl,
    pub initialize: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> HResult,
}

/// IStream vtable (objidl.h): IUnknown + ISequentialStream
/// (Read/Write) + Seek/SetSize/CopyTo/Commit/Revert/LockRegion/
/// UnlockRegion/Stat/Clone. We only call Read and Seek; the
/// rest are declared so the layout is exact and test fakes can
/// implement the whole table.
#[repr(C)]
pub struct IStreamVtbl {
    pub base: IUnknownVtbl,
    pub read: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut u32) -> HResult,
    pub write: unsafe extern "system" fn(*mut c_void, *const c_void, u32, *mut u32) -> HResult,
    pub seek: unsafe extern "system" fn(*mut c_void, i64, u32, *mut u64) -> HResult,
    pub set_size: unsafe extern "system" fn(*mut c_void, u64) -> HResult,
    pub copy_to:
        unsafe extern "system" fn(*mut c_void, *mut c_void, u64, *mut u64, *mut u64) -> HResult,
    pub commit: unsafe extern "system" fn(*mut c_void, u32) -> HResult,
    pub revert: unsafe extern "system" fn(*mut c_void) -> HResult,
    pub lock_region: unsafe extern "system" fn(*mut c_void, u64, u64, u32) -> HResult,
    pub unlock_region: unsafe extern "system" fn(*mut c_void, u64, u64, u32) -> HResult,
    pub stat: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> HResult,
    pub clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult,
}

/// Largest stream we will buffer for a thumbnail. Explorer runs
/// providers in-proc, so an unbounded read of a hostile or huge
/// file would bloat (or OOM) Explorer itself; 32 MiB covers any
/// plausible photo while keeping the worst case bounded.
pub const MAX_THUMBNAIL_STREAM_BYTES: usize = 32 * 1024 * 1024;

/// Read an `IStream` to EOF from the start. Best-effort seek to
/// offset 0 first (Explorer normally hands over a fresh stream,
/// but a reused provider may have a moved cursor). Returns
/// `None` on read error or if the stream exceeds
/// [`MAX_THUMBNAIL_STREAM_BYTES`].
///
/// # Safety
/// `stream` must be a valid `IStream` interface pointer.
pub unsafe fn read_stream_all(stream: *mut c_void) -> Option<Vec<u8>> {
    if stream.is_null() {
        return None;
    }
    let vtbl = *(stream as *const *const IStreamVtbl);
    const STREAM_SEEK_SET: u32 = 0;
    // Ignore seek failure: read from wherever the cursor is.
    let _ = ((*vtbl).seek)(stream, 0, STREAM_SEEK_SET, std::ptr::null_mut());
    let mut data = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let mut read: u32 = 0;
        let hr = ((*vtbl).read)(
            stream,
            chunk.as_mut_ptr() as *mut c_void,
            chunk.len() as u32,
            &mut read,
        );
        if hr < 0 {
            return None;
        }
        if read == 0 {
            break; // EOF (S_OK with 0 bytes, or S_FALSE)
        }
        let read = (read as usize).min(chunk.len());
        if data.len() + read > MAX_THUMBNAIL_STREAM_BYTES {
            return None;
        }
        data.extend_from_slice(&chunk[..read]);
        if hr == S_FALSE {
            break;
        }
    }
    Some(data)
}

/// IClassFactory vtable.
#[repr(C)]
pub struct IClassFactoryVtbl {
    pub base: IUnknownVtbl,
    pub create_instance: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const Guid,
        *mut *mut c_void,
    ) -> HResult,
    pub lock_server: unsafe extern "system" fn(*mut c_void, i32) -> HResult,
}

/// The provider object. Two interface pointers (thumbnail +
/// initialize-with-stream) share one refcount, the standard
/// multi-interface COM layout: each interface pointer points at
/// its own vtable slot inside the object, and methods recover
/// the object via offset.
#[repr(C)]
pub struct ThumbnailProvider {
    thumbnail_vtbl: *const IThumbnailProviderVtbl,
    stream_vtbl: *const IInitializeWithStreamVtbl,
    refs: AtomicU32,
    /// IStream handed to Initialize (owned reference), if any.
    stream: *mut c_void,
}

// SAFETY: Explorer may call from a thread pool; the refcount is
// atomic and the stream pointer is only touched under the
// apartment model we register (ThreadingModel=Apartment).
unsafe impl Send for ThumbnailProvider {}
unsafe impl Sync for ThumbnailProvider {}

static OBJECT_COUNT: AtomicU32 = AtomicU32::new(0);
static LOCK_COUNT: AtomicU32 = AtomicU32::new(0);

unsafe fn provider_from_thumbnail(this: *mut c_void) -> *mut ThumbnailProvider {
    this as *mut ThumbnailProvider
}
unsafe fn provider_from_stream(this: *mut c_void) -> *mut ThumbnailProvider {
    // stream_vtbl is the second field.
    (this as *mut u8).sub(std::mem::size_of::<usize>()) as *mut ThumbnailProvider
}

unsafe extern "system" fn provider_qi(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let provider = provider_from_thumbnail(this);
    let iid = &*iid;
    let iface = if *iid == IID_IUNKNOWN || *iid == IID_ITHUMBNAIL_PROVIDER {
        provider as *mut c_void
    } else if *iid == IID_IINITIALIZE_WITH_STREAM {
        // Address of the second vtable slot.
        (&mut (*provider).stream_vtbl) as *mut _ as *mut c_void
    } else {
        *out = std::ptr::null_mut();
        return E_NOINTERFACE;
    };
    *out = iface;
    provider_add_ref(provider as *mut c_void);
    S_OK
}

unsafe extern "system" fn provider_qi_stream(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    provider_qi(provider_from_stream(this) as *mut c_void, iid, out)
}

unsafe extern "system" fn provider_add_ref(this: *mut c_void) -> u32 {
    let provider = provider_from_thumbnail(this);
    (*provider).refs.fetch_add(1, Ordering::SeqCst) + 1
}
unsafe extern "system" fn provider_add_ref_stream(this: *mut c_void) -> u32 {
    provider_add_ref(provider_from_stream(this) as *mut c_void)
}

unsafe extern "system" fn provider_release(this: *mut c_void) -> u32 {
    let provider = provider_from_thumbnail(this);
    let refs = (*provider).refs.fetch_sub(1, Ordering::SeqCst) - 1;
    if refs == 0 {
        // Release the stored stream, then free the object.
        let stream = (*provider).stream;
        if !stream.is_null() {
            let vtbl = *(stream as *const *const IUnknownVtbl);
            ((*vtbl).release)(stream);
        }
        drop(Box::from_raw(provider));
        OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
    refs
}
unsafe extern "system" fn provider_release_stream(this: *mut c_void) -> u32 {
    provider_release(provider_from_stream(this) as *mut c_void)
}

/// `IThumbnailProvider::GetThumbnail`: read the stream handed
/// to `Initialize`, decode + scale via the injected decoder,
/// and hand Explorer a caller-owned 32bpp top-down DIB section
/// (`WTSAT_ARGB`, premultiplied BGRA). Any failure is `E_FAIL`
/// (or `E_NOTIMPL` when no decoder is registered) so Explorer
/// falls back to its built-in handler instead of showing a
/// broken thumbnail.
unsafe extern "system" fn provider_get_thumbnail(
    this: *mut c_void,
    cx: u32,
    phbmp: *mut isize,
    pdw_alpha: *mut u32,
) -> HResult {
    if phbmp.is_null() || pdw_alpha.is_null() {
        return E_POINTER;
    }
    *phbmp = 0;
    *pdw_alpha = WTSAT_UNKNOWN;
    if cx == 0 {
        return E_INVALIDARG;
    }
    let Some(decoder) = THUMBNAIL_DECODER.get() else {
        return E_NOTIMPL;
    };
    let provider = provider_from_thumbnail(this);
    let stream = (*provider).stream;
    if stream.is_null() {
        return E_FAIL; // Initialize was never called
    }
    let Some(data) = read_stream_all(stream) else {
        return E_FAIL;
    };
    // The decoder runs in Explorer's process; never let a panic
    // cross the COM boundary. (Release builds use panic=abort,
    // where this cannot catch — the decoders are Result-based
    // and the stream is size-capped above; see
    // docs/SHELL_INTEGRATION.md.)
    let decoded = std::panic::catch_unwind(|| decoder(&data, cx));
    let pixels = match decoded {
        Ok(Some(pixels)) => pixels,
        _ => return E_FAIL,
    };
    if pixels.width == 0
        || pixels.height == 0
        || pixels.width > cx
        || pixels.height > cx
        || pixels.argb.len() != (pixels.width as usize) * (pixels.height as usize)
    {
        return E_FAIL;
    }
    #[cfg(windows)]
    {
        match create_dib_thumbnail(&pixels) {
            Some(hbmp) => {
                *phbmp = hbmp;
                *pdw_alpha = WTSAT_ARGB;
                S_OK
            }
            None => E_FAIL,
        }
    }
    #[cfg(not(windows))]
    {
        // No HBITMAP off Windows; the decode path above still
        // runs so unit tests can exercise it with a fake stream.
        let _ = pixels;
        E_NOTIMPL
    }
}

/// Build the `HBITMAP` for `GetThumbnail`: 32bpp top-down
/// `CreateDIBSection`, pixels copied as premultiplied BGRA.
/// Caller owns the bitmap (`DeleteObject` when done).
#[cfg(windows)]
fn create_dib_thumbnail(pixels: &ThumbnailPixels) -> Option<isize> {
    #[repr(C)]
    struct BitmapInfoHeader {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bit_count: u16,
        compression: u32,
        size_image: u32,
        x_pels_per_meter: i32,
        y_pels_per_meter: i32,
        clr_used: u32,
        clr_important: u32,
    }
    #[link(name = "gdi32")]
    extern "system" {
        fn CreateDIBSection(
            hdc: isize,
            bmi: *const BitmapInfoHeader,
            usage: u32,
            bits: *mut *mut c_void,
            section: isize,
            offset: u32,
        ) -> isize;
        fn DeleteObject(obj: isize) -> i32;
    }
    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;
    let header = BitmapInfoHeader {
        size: std::mem::size_of::<BitmapInfoHeader>() as u32,
        width: pixels.width as i32,
        // Negative height = top-down rows, matching our pixels.
        height: -(pixels.height as i32),
        planes: 1,
        bit_count: 32,
        compression: BI_RGB,
        size_image: 0,
        x_pels_per_meter: 0,
        y_pels_per_meter: 0,
        clr_used: 0,
        clr_important: 0,
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let hbmp = unsafe { CreateDIBSection(0, &header, DIB_RGB_COLORS, &mut bits, 0, 0) };
    if hbmp == 0 || bits.is_null() {
        if hbmp != 0 {
            unsafe { DeleteObject(hbmp) };
        }
        return None;
    }
    // 32bpp rows are already DWORD-aligned; no padding needed.
    let out = bits as *mut u8;
    for (i, &argb) in pixels.argb.iter().enumerate() {
        let bgra = premultiplied_bgra(argb);
        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), out.add(i * 4), 4);
        }
    }
    Some(hbmp)
}

unsafe extern "system" fn provider_initialize(
    this: *mut c_void,
    stream: *mut c_void,
    _mode: u32,
) -> HResult {
    if stream.is_null() {
        return E_POINTER;
    }
    let provider = provider_from_stream(this);
    // Take our own reference; release any previous stream.
    let vtbl = *(stream as *const *const IUnknownVtbl);
    ((*vtbl).add_ref)(stream);
    let old = (*provider).stream;
    if !old.is_null() {
        let old_vtbl = *(old as *const *const IUnknownVtbl);
        ((*old_vtbl).release)(old);
    }
    (*provider).stream = stream;
    S_OK
}

static THUMBNAIL_VTBL: IThumbnailProviderVtbl = IThumbnailProviderVtbl {
    base: IUnknownVtbl {
        query_interface: provider_qi,
        add_ref: provider_add_ref,
        release: provider_release,
    },
    get_thumbnail: provider_get_thumbnail,
};
static STREAM_VTBL: IInitializeWithStreamVtbl = IInitializeWithStreamVtbl {
    base: IUnknownVtbl {
        query_interface: provider_qi_stream,
        add_ref: provider_add_ref_stream,
        release: provider_release_stream,
    },
    initialize: provider_initialize,
};

impl ThumbnailProvider {
    /// Create with refcount 1 (the caller's reference).
    pub fn new() -> *mut ThumbnailProvider {
        OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        Box::into_raw(Box::new(ThumbnailProvider {
            thumbnail_vtbl: &THUMBNAIL_VTBL,
            stream_vtbl: &STREAM_VTBL,
            refs: AtomicU32::new(1),
            stream: std::ptr::null_mut(),
        }))
    }
}

/// Class factory for both CLSIDs (preview handler object is not
/// implemented yet; its factory returns E_NOTIMPL on create).
#[repr(C)]
pub struct ClassFactory {
    vtbl: *const IClassFactoryVtbl,
    refs: AtomicU32,
    clsid: Guid,
}

unsafe extern "system" fn factory_qi(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let iid = &*iid;
    if *iid == IID_IUNKNOWN || *iid == IID_ICLASS_FACTORY {
        *out = this;
        factory_add_ref(this);
        S_OK
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}
unsafe extern "system" fn factory_add_ref(this: *mut c_void) -> u32 {
    let factory = this as *mut ClassFactory;
    (*factory).refs.fetch_add(1, Ordering::SeqCst) + 1
}
unsafe extern "system" fn factory_release(this: *mut c_void) -> u32 {
    let factory = this as *mut ClassFactory;
    let refs = (*factory).refs.fetch_sub(1, Ordering::SeqCst) - 1;
    if refs == 0 {
        drop(Box::from_raw(factory));
        OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
    refs
}
unsafe extern "system" fn factory_create_instance(
    this: *mut c_void,
    outer: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    if !outer.is_null() {
        return E_NOINTERFACE; // aggregation not supported
    }
    let factory = this as *mut ClassFactory;
    if (*factory).clsid == CLSID_PREVIEW {
        // TODO(ship): PreviewHandler object (IPreviewHandler +
        // IInitializeWithStream + IObjectWithSite).
        return E_NOTIMPL;
    }
    let provider = ThumbnailProvider::new();
    let hr = provider_qi(provider as *mut c_void, iid, out);
    // QueryInterface took its own reference; drop the creator's.
    provider_release(provider as *mut c_void);
    hr
}
unsafe extern "system" fn factory_lock_server(_this: *mut c_void, lock: i32) -> HResult {
    if lock != 0 {
        LOCK_COUNT.fetch_add(1, Ordering::SeqCst);
    } else {
        LOCK_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
    S_OK
}

static FACTORY_VTBL: IClassFactoryVtbl = IClassFactoryVtbl {
    base: IUnknownVtbl {
        query_interface: factory_qi,
        add_ref: factory_add_ref,
        release: factory_release,
    },
    create_instance: factory_create_instance,
    lock_server: factory_lock_server,
};

/// Standard COM DLL entry point, re-exported as
/// `DllGetClassObject` by the `crabby-shell-dll` cdylib. Here
/// it is a plain function so it also type-checks (and is
/// unit-tested) in non-Windows builds.
///
/// # Safety
/// `clsid`, `iid`, and `out` must be valid pointers per COM rules.
pub unsafe fn dll_get_class_object(
    clsid: *const Guid,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if clsid.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    let clsid = *clsid;
    if clsid != CLSID_THUMBNAIL && clsid != CLSID_PREVIEW {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
    let factory = Box::into_raw(Box::new(ClassFactory {
        vtbl: &FACTORY_VTBL,
        refs: AtomicU32::new(1),
        clsid,
    }));
    let hr = factory_qi(factory as *mut c_void, iid, out);
    factory_release(factory as *mut c_void);
    hr
}

/// S_OK when no objects or locks remain (DLL may unload).
pub fn dll_can_unload_now() -> HResult {
    if OBJECT_COUNT.load(Ordering::SeqCst) == 0 && LOCK_COUNT.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

/// Path of the module this code is running in (the DLL when
/// loaded by Explorer/regsvr32, the exe/test binary otherwise),
/// via `GetModuleHandleExW(FROM_ADDRESS)` so no `DllMain`
/// bookkeeping is needed.
#[cfg(windows)]
fn module_path() -> Option<std::path::PathBuf> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut isize) -> i32;
        fn GetModuleFileNameW(module: isize, buf: *mut u16, size: u32) -> u32;
    }
    const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: u32 = 0x0000_0002;
    const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;
    let mut module: isize = 0;
    let ok = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            module_path as *const u16,
            &mut module,
        )
    };
    if ok == 0 || module == 0 {
        return None;
    }
    let mut buf = vec![0u16; 1024];
    loop {
        let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) };
        if len == 0 {
            return None;
        }
        if (len as usize) < buf.len() {
            buf.truncate(len as usize);
            return Some(std::path::PathBuf::from(String::from_utf16_lossy(&buf)));
        }
        if buf.len() >= 32 * 1024 {
            return None;
        }
        buf.resize(buf.len() * 2, 0);
    }
}

/// `DllRegisterServer`: write the per-user (`HKCU`) thumbnail +
/// preview handler registration pointing at this DLL. Same plan
/// the app writes from Settings → System; `regsvr32
/// crabby_shell.dll` needs no admin rights. The DLL is expected
/// beside `crabbyfiles.exe`; the plan derives the DLL path from
/// the sibling exe path, so registration always names the DLL
/// that is actually running this code.
pub fn dll_register_server() -> HResult {
    #[cfg(windows)]
    {
        use super::shell::{reg_write, windows_registry_plan, ShellOptions};
        let Some(dll) = module_path() else {
            return E_FAIL;
        };
        let exe = dll
            .parent()
            .map(|dir| dir.join("crabbyfiles.exe"))
            .unwrap_or_else(|| std::path::PathBuf::from("crabbyfiles.exe"));
        let options = ShellOptions {
            default_file_manager: false,
            context_menus: false,
            thumbnail_preview_handlers: true,
        };
        for value in windows_registry_plan(&exe, options) {
            if reg_write(&value).is_err() {
                return E_FAIL;
            }
        }
        S_OK
    }
    #[cfg(not(windows))]
    {
        E_NOTIMPL
    }
}

/// `DllUnregisterServer`: remove the handler keys
/// [`dll_register_server`] wrote (CLSID keys, ShellEx entries,
/// PreviewHandlers list value; the shared removals plan also
/// cleans stale pre-rename UnifyExplorer keys). Context menus /
/// default-handler registration owned by the app are left alone.
pub fn dll_unregister_server() -> HResult {
    #[cfg(windows)]
    {
        use super::shell::{
            reg_delete_tree, reg_delete_value, windows_registry_removals, ShellOptions,
            PREVIEW_CLSID,
        };
        let options_off = ShellOptions {
            default_file_manager: false,
            context_menus: false,
            thumbnail_preview_handlers: true,
        };
        for key in windows_registry_removals(options_off) {
            reg_delete_tree(&key);
        }
        reg_delete_value(
            r"Software\Microsoft\Windows\CurrentVersion\PreviewHandlers",
            PREVIEW_CLSID,
        );
        S_OK
    }
    #[cfg(not(windows))]
    {
        E_NOTIMPL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiply_bgra_layout() {
        // Opaque red: bytes B,G,R,A.
        assert_eq!(premultiplied_bgra(0xffff_0000), [0, 0, 255, 255]);
        // Fully transparent: color channels zeroed.
        assert_eq!(premultiplied_bgra(0x00ff_8040), [0, 0, 0, 0]);
        // Half alpha white: ~128 per channel.
        assert_eq!(premultiplied_bgra(0x80ff_ffff), [128, 128, 128, 128]);
    }

    #[test]
    fn class_object_rejects_unknown_clsid_and_nulls() {
        let unknown = Guid::new(1, 2, 3, [4; 8]);
        let mut out: *mut c_void = std::ptr::null_mut();
        unsafe {
            assert_eq!(
                dll_get_class_object(&unknown, &IID_ICLASS_FACTORY, &mut out),
                CLASS_E_CLASSNOTAVAILABLE
            );
            assert!(out.is_null());
            assert_eq!(
                dll_get_class_object(std::ptr::null(), &IID_ICLASS_FACTORY, &mut out),
                E_POINTER
            );
        }
    }

    #[test]
    fn factory_creates_thumbnail_provider_with_both_interfaces() {
        unsafe {
            let mut factory: *mut c_void = std::ptr::null_mut();
            assert_eq!(
                dll_get_class_object(&CLSID_THUMBNAIL, &IID_ICLASS_FACTORY, &mut factory),
                S_OK
            );
            assert!(!factory.is_null());
            let fvtbl = *(factory as *const *const IClassFactoryVtbl);
            let mut provider: *mut c_void = std::ptr::null_mut();
            assert_eq!(
                ((*fvtbl).create_instance)(
                    factory,
                    std::ptr::null_mut(),
                    &IID_ITHUMBNAIL_PROVIDER,
                    &mut provider,
                ),
                S_OK
            );
            assert!(!provider.is_null());
            // QI for IInitializeWithStream gives the second slot,
            // and QI back to IThumbnailProvider is identity-stable.
            let pvtbl = *(provider as *const *const IThumbnailProviderVtbl);
            let mut stream_iface: *mut c_void = std::ptr::null_mut();
            assert_eq!(
                ((*pvtbl).base.query_interface)(
                    provider,
                    &IID_IINITIALIZE_WITH_STREAM,
                    &mut stream_iface,
                ),
                S_OK
            );
            assert_ne!(stream_iface, provider);
            let svtbl = *(stream_iface as *const *const IInitializeWithStreamVtbl);
            let mut back: *mut c_void = std::ptr::null_mut();
            assert_eq!(
                ((*svtbl).base.query_interface)(stream_iface, &IID_ITHUMBNAIL_PROVIDER, &mut back),
                S_OK
            );
            assert_eq!(back, provider);
            // Unknown IID -> E_NOINTERFACE, out nulled.
            let mut none: *mut c_void = provider;
            assert_eq!(
                ((*pvtbl).base.query_interface)(provider, &IID_IPREVIEW_HANDLER, &mut none),
                E_NOINTERFACE
            );
            assert!(none.is_null());
            // Release all three references (create + two QIs);
            // the last one frees the object.
            ((*pvtbl).base.release)(back);
            ((*svtbl).base.release)(stream_iface);
            assert_eq!(((*pvtbl).base.release)(provider), 0);
            ((*fvtbl).base.release)(factory);
        }
    }

    #[test]
    fn preview_factory_is_not_implemented_yet() {
        unsafe {
            let mut factory: *mut c_void = std::ptr::null_mut();
            assert_eq!(
                dll_get_class_object(&CLSID_PREVIEW, &IID_ICLASS_FACTORY, &mut factory),
                S_OK
            );
            let fvtbl = *(factory as *const *const IClassFactoryVtbl);
            let mut out: *mut c_void = std::ptr::null_mut();
            assert_eq!(
                ((*fvtbl).create_instance)(
                    factory,
                    std::ptr::null_mut(),
                    &IID_IPREVIEW_HANDLER,
                    &mut out,
                ),
                E_NOTIMPL
            );
            assert!(out.is_null());
            ((*fvtbl).base.release)(factory);
        }
    }

    // -- Fake IStream over a byte vec, for read_stream_all and
    //    GetThumbnail-without-HBITMAP coverage on any OS. --
    #[repr(C)]
    struct FakeStream {
        vtbl: *const IStreamVtbl,
        data: Vec<u8>,
        pos: usize,
        refs: AtomicU32,
    }
    unsafe extern "system" fn fake_qi(
        this: *mut c_void,
        _iid: *const Guid,
        out: *mut *mut c_void,
    ) -> HResult {
        *out = this;
        fake_add_ref(this);
        S_OK
    }
    unsafe extern "system" fn fake_add_ref(this: *mut c_void) -> u32 {
        (*(this as *mut FakeStream))
            .refs
            .fetch_add(1, Ordering::SeqCst)
            + 1
    }
    unsafe extern "system" fn fake_release(this: *mut c_void) -> u32 {
        let refs = (*(this as *mut FakeStream))
            .refs
            .fetch_sub(1, Ordering::SeqCst)
            - 1;
        if refs == 0 {
            drop(Box::from_raw(this as *mut FakeStream));
        }
        refs
    }
    unsafe extern "system" fn fake_read(
        this: *mut c_void,
        buf: *mut c_void,
        count: u32,
        read: *mut u32,
    ) -> HResult {
        let fake = &mut *(this as *mut FakeStream);
        let n = (fake.data.len() - fake.pos).min(count as usize);
        std::ptr::copy_nonoverlapping(fake.data.as_ptr().add(fake.pos), buf as *mut u8, n);
        fake.pos += n;
        if !read.is_null() {
            *read = n as u32;
        }
        if n == 0 {
            S_FALSE
        } else {
            S_OK
        }
    }
    unsafe extern "system" fn fake_seek(
        this: *mut c_void,
        offset: i64,
        origin: u32,
        _new_pos: *mut u64,
    ) -> HResult {
        let fake = &mut *(this as *mut FakeStream);
        if origin == 0 {
            fake.pos = offset.max(0) as usize;
        }
        S_OK
    }
    unsafe extern "system" fn fake_notimpl2(_this: *mut c_void, _a: u32) -> HResult {
        E_NOTIMPL
    }
    unsafe extern "system" fn fake_write(
        _this: *mut c_void,
        _buf: *const c_void,
        _count: u32,
        _written: *mut u32,
    ) -> HResult {
        E_NOTIMPL
    }
    unsafe extern "system" fn fake_set_size(_this: *mut c_void, _size: u64) -> HResult {
        E_NOTIMPL
    }
    unsafe extern "system" fn fake_copy_to(
        _this: *mut c_void,
        _dest: *mut c_void,
        _count: u64,
        _read: *mut u64,
        _written: *mut u64,
    ) -> HResult {
        E_NOTIMPL
    }
    unsafe extern "system" fn fake_revert(_this: *mut c_void) -> HResult {
        E_NOTIMPL
    }
    unsafe extern "system" fn fake_lock(
        _this: *mut c_void,
        _offset: u64,
        _count: u64,
        _ty: u32,
    ) -> HResult {
        E_NOTIMPL
    }
    unsafe extern "system" fn fake_stat(
        _this: *mut c_void,
        _stat: *mut c_void,
        _flag: u32,
    ) -> HResult {
        E_NOTIMPL
    }
    unsafe extern "system" fn fake_clone(_this: *mut c_void, _out: *mut *mut c_void) -> HResult {
        E_NOTIMPL
    }
    static FAKE_VTBL: IStreamVtbl = IStreamVtbl {
        base: IUnknownVtbl {
            query_interface: fake_qi,
            add_ref: fake_add_ref,
            release: fake_release,
        },
        read: fake_read,
        write: fake_write,
        seek: fake_seek,
        set_size: fake_set_size,
        copy_to: fake_copy_to,
        commit: fake_notimpl2,
        revert: fake_revert,
        lock_region: fake_lock,
        unlock_region: fake_lock,
        stat: fake_stat,
        clone: fake_clone,
    };

    #[test]
    fn read_stream_all_reads_from_start_to_eof() {
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let fake = Box::into_raw(Box::new(FakeStream {
            vtbl: &FAKE_VTBL,
            data: data.clone(),
            pos: 12345, // cursor moved; reader must seek to 0
            refs: AtomicU32::new(1),
        }));
        unsafe {
            assert_eq!(read_stream_all(fake as *mut c_void), Some(data));
            assert_eq!(read_stream_all(std::ptr::null_mut()), None);
            fake_release(fake as *mut c_void);
        }
    }

    #[test]
    fn get_thumbnail_without_stream_or_decoder_fails_cleanly() {
        // No decoder is registered in the platform test binary
        // (only the DLL crate registers one), and this provider
        // has no stream either; both must be clean HRESULTs,
        // never a crash, with out-params reset.
        let provider = ThumbnailProvider::new();
        let mut hbmp: isize = 42;
        let mut alpha: u32 = 42;
        unsafe {
            let hr = provider_get_thumbnail(provider as *mut c_void, 256, &mut hbmp, &mut alpha);
            assert!(hr == E_NOTIMPL || hr == E_FAIL, "hr={hr:#x}");
            assert_eq!(hbmp, 0);
            assert_eq!(alpha, WTSAT_UNKNOWN);
            assert_eq!(
                provider_get_thumbnail(provider as *mut c_void, 0, &mut hbmp, &mut alpha),
                E_INVALIDARG
            );
            assert_eq!(
                provider_get_thumbnail(
                    provider as *mut c_void,
                    256,
                    std::ptr::null_mut(),
                    &mut alpha
                ),
                E_POINTER
            );
            provider_release(provider as *mut c_void);
        }
    }
}
