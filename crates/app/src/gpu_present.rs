//! GPU presentation glue: `CRABBY_GPU=0|1|auto` (env wins) over the
//! Settings → System "GPU acceleration" choice. `auto`/`1` try to
//! create a Vulkan presenter for the window; any failure (no loader,
//! no device, native Wayland raw-protocol backend, surface lost)
//! falls back to CPU presentation for the rest of the session and is
//! reported once on stderr / in the status line. The app still
//! CPU-composites each frame; the presenter uploads it as a texture
//! and presents through the swapchain (vsync, no XPutImage). The
//! quad-batching API (`render::gpu::GpuPresenter::present_quads`) is
//! ready for draw code that emits quads directly.

use platform::{NativeHandle, Window};
use render::gpu::{GpuPresenter, NativeSurface};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum GpuMode {
    Auto,
    On,
    Off,
}

impl GpuMode {
    pub(crate) fn id(self) -> &'static str {
        match self {
            GpuMode::Auto => "auto",
            GpuMode::On => "on",
            GpuMode::Off => "off",
        }
    }
    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "auto" => Some(GpuMode::Auto),
            "on" | "1" | "true" => Some(GpuMode::On),
            "off" | "0" | "false" => Some(GpuMode::Off),
            _ => None,
        }
    }
    /// Env `CRABBY_GPU` overrides the persisted setting.
    pub(crate) fn effective(setting: GpuMode) -> GpuMode {
        match std::env::var("CRABBY_GPU").ok().as_deref() {
            Some("0") | Some("off") | Some("false") => GpuMode::Off,
            Some("1") | Some("on") | Some("true") => GpuMode::On,
            Some("auto") => GpuMode::Auto,
            _ => setting,
        }
    }
}

pub(crate) struct GpuPresent {
    presenter: Option<GpuPresenter>,
    tried: bool,
    pub(crate) status: String,
}

impl GpuPresent {
    pub(crate) fn new() -> Self {
        Self {
            presenter: None,
            tried: false,
            status: String::new(),
        }
    }

    /// Present `pixels` (ARGB8888) via GPU when enabled/available.
    /// Returns true when the GPU presented the frame; false means the
    /// caller should CPU-present. `mode` is re-read each frame so a
    /// Settings change takes effect live (turning off drops the
    /// presenter; turning on retries creation).
    pub(crate) fn present(
        &mut self,
        window: &dyn Window,
        mode: GpuMode,
        pixels: &[u32],
        width: u32,
        height: u32,
    ) -> bool {
        if mode == GpuMode::Off {
            if self.presenter.take().is_some() {
                self.status = "GPU presentation off".into();
            }
            self.tried = false;
            return false;
        }
        if self.presenter.is_none() {
            if self.tried {
                return false;
            }
            self.tried = true;
            let surface = match window.native_handle() {
                Some(NativeHandle::Xlib { display, window }) => {
                    NativeSurface::Xlib { display, window }
                }
                Some(NativeHandle::Wayland { display, surface }) => {
                    NativeSurface::Wayland { display, surface }
                }
                Some(NativeHandle::Win32 { hwnd, hinstance }) => {
                    NativeSurface::Win32 { hwnd, hinstance }
                }
                None => {
                    self.status =
                        "GPU unavailable: this window backend has no native surface".into();
                    eprintln!("crabbyfiles: {}", self.status);
                    return false;
                }
            };
            match GpuPresenter::new(surface, width, height) {
                Ok(presenter) => {
                    self.status = format!("GPU presentation on {}", presenter.device_name());
                    eprintln!("crabbyfiles: {}", self.status);
                    self.presenter = Some(presenter);
                }
                Err(err) => {
                    self.status = format!("GPU unavailable ({err}); using CPU presentation");
                    eprintln!("crabbyfiles: {}", self.status);
                    return false;
                }
            }
        }
        let presenter = self.presenter.as_mut().expect("created above");
        match presenter.present_framebuffer(pixels, width, height) {
            Ok(()) => true,
            Err(err) => {
                self.status = format!("GPU presentation failed ({err}); using CPU presentation");
                eprintln!("crabbyfiles: {}", self.status);
                self.presenter = None;
                // Stay on CPU for the session; toggling the setting
                // off/on retries (see mode==Off branch resetting tried).
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_mode_ids_round_trip() {
        for mode in [GpuMode::Auto, GpuMode::On, GpuMode::Off] {
            assert_eq!(GpuMode::from_id(mode.id()), Some(mode));
        }
        assert_eq!(GpuMode::from_id("1"), Some(GpuMode::On));
        assert_eq!(GpuMode::from_id("0"), Some(GpuMode::Off));
        assert_eq!(GpuMode::from_id("banana"), None);
    }
}
