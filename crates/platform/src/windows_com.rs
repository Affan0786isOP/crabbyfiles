//! Windows shell COM handlers — **skeleton, not yet shipped**.
//!
//! Explorer thumbnail providers and preview handlers are in-proc
//! COM servers: they must live in a DLL (`crabby_shell.dll` beside
//! the exe), not in the main executable. This module contains the
//! hand-declared COM vtables and a class factory so the design is
//! type-checked for `x86_64-pc-windows-gnu` today; the remaining
//! work to ship it is:
//!
//! 1. a `cdylib` crate (`crabby-shell-dll`) re-exporting
//!    `DllGetClassObject` / `DllCanUnloadNow` /
//!    `DllRegisterServer` / `DllUnregisterServer` from here;
//! 2. real `GetThumbnail` (decode via `render::image`, build an
//!    `HBITMAP` with `CreateDIBSection`) and preview rendering
//!    (host our CPU painter in the preview HWND);
//! 3. verifying every IID below against the Windows SDK headers
//!    (`thumbcache.h`, `shobjidl_core.h`) on a real Windows box —
//!    this code has never run on Windows.
//!
//! Registration (CLSID keys, `SystemFileAssociations` ShellEx
//! entries, PreviewHandlers list) is already handled by
//! [`super::shell::windows_registry_plan`]; Explorer ignores the
//! registration while the DLL is missing, so enabling the toggle
//! early is harmless.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

pub type HResult = i32;
pub const S_OK: HResult = 0;
pub const E_NOINTERFACE: HResult = 0x8000_4002u32 as i32;
pub const E_NOTIMPL: HResult = 0x8000_4001u32 as i32;
pub const E_POINTER: HResult = 0x8000_4003u32 as i32;
pub const CLASS_E_CLASSNOTAVAILABLE: HResult = 0x8004_0111u32 as i32;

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

unsafe extern "system" fn provider_get_thumbnail(
    _this: *mut c_void,
    _cx: u32,
    phbmp: *mut isize,
    pdw_alpha: *mut u32,
) -> HResult {
    if phbmp.is_null() || pdw_alpha.is_null() {
        return E_POINTER;
    }
    *phbmp = 0;
    *pdw_alpha = WTSAT_UNKNOWN;
    // TODO(ship): read the IStream, decode with render::image,
    // scale to cx, CreateDIBSection 32bpp top-down, copy pixels
    // (premultiplied BGRA), report WTSAT_ARGB.
    E_NOTIMPL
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

/// Standard COM DLL entry point. In the future `crabby_shell.dll`
/// cdylib this is re-exported; here it is a plain function so it
/// type-checks in the exe build too.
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
        1 // S_FALSE
    }
}
