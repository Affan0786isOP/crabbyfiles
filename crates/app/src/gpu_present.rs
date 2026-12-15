//! GPU presentation glue: `CRABBY_GPU=0|1|auto` (env wins) over the
//! Settings → System "GPU acceleration" choice. `auto`/`1` try to
//! create a Vulkan presenter for the window; any failure (no loader,
//! no device, native Wayland raw-protocol backend, surface lost)
//! falls back to CPU presentation for the rest of the session and is
//! reported once on stderr / in the status line.
//!
//! Frames arrive as a recorded [`Scene`]: backgrounds, rows, borders,
//! icon strokes, shadows, and gradients are SDF quads, text is
//! glyph-atlas quads, thumbnails and polygon icon shapes are
//! image-atlas quads — one batched, scissored draw sequence through
//! the swapchain (vsync, no full-frame upload, no XPutImage).
//! Unchanged atlas textures are not re-uploaded. On any failure the
//! caller replays the same scene onto the CPU framebuffer, so the
//! frame is identical either way.

use platform::{NativeHandle, Window};
use render::gpu::{GpuPresenter, NativeSurface};
use render::Scene;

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

    /// Texture bytes uploaded by the most recent GPU present.
    pub(crate) fn last_upload_bytes(&self) -> u64 {
        self.presenter
            .as_ref()
            .map(|p| p.last_upload_bytes())
            .unwrap_or(0)
    }

    /// Create the presenter on first use. Returns false when GPU
    /// presentation is off/unavailable (caller CPU-presents).
    fn ensure_presenter(
        &mut self,
        window: &dyn Window,
        mode: GpuMode,
        width: u32,
        height: u32,
    ) -> bool {
        if mode == GpuMode::Off {
            if self.presenter.take().is_some() {
                self.status = crate::i18n::t("gpu.off");
            }
            self.tried = false;
            return false;
        }
        if self.presenter.is_some() {
            return true;
        }
        if self.tried {
            return false;
        }
        self.tried = true;
        let surface = match window.native_handle() {
            Some(NativeHandle::Xlib { display, window }) => NativeSurface::Xlib { display, window },
            Some(NativeHandle::Wayland { display, surface }) => {
                NativeSurface::Wayland { display, surface }
            }
            Some(NativeHandle::Win32 { hwnd, hinstance }) => {
                NativeSurface::Win32 { hwnd, hinstance }
            }
            // Cocoa handle exists for the accessibility bridge;
            // there is no Vulkan surface for it (CPU present).
            Some(NativeHandle::Cocoa { .. }) | None => {
                self.status = crate::i18n::t("gpu.no_surface");
                eprintln!("crabbyfiles: {}", self.status);
                return false;
            }
        };
        match GpuPresenter::new(surface, width, height) {
            Ok(presenter) => {
                self.status = crate::i18n::tf(
                    "gpu.compositing_on",
                    &[("device", &presenter.device_name())],
                );
                eprintln!("crabbyfiles: {}", self.status);
                self.presenter = Some(presenter);
                true
            }
            Err(err) => {
                self.status =
                    crate::i18n::tf("gpu.unavailable_cpu", &[("error", &err.to_string())]);
                eprintln!("crabbyfiles: {}", self.status);
                false
            }
        }
    }

    fn note_failure(&mut self, err: &render::gpu::GpuError) {
        self.status = crate::i18n::tf("gpu.failed_cpu", &[("error", &err.to_string())]);
        eprintln!("crabbyfiles: {}", self.status);
        self.presenter = None;
        // Stay on CPU for the session; toggling the setting
        // off/on retries (see ensure_presenter resetting tried).
    }

    /// Present a recorded scene as GPU quads. Returns true when the
    /// GPU presented the frame; false means the caller should replay
    /// the scene on the CPU and present that. `mode` is re-read each
    /// frame so a Settings change takes effect live.
    pub(crate) fn present_scene(
        &mut self,
        window: &dyn Window,
        mode: GpuMode,
        scene: &Scene,
    ) -> bool {
        if !self.ensure_presenter(window, mode, scene.width(), scene.height()) {
            return false;
        }
        let presenter = self.presenter.as_mut().expect("ensured above");
        match presenter.present_quads_batched(
            scene.width(),
            scene.height(),
            [0.0, 0.0, 0.0, 1.0],
            scene.quads(),
            scene.batches(),
            scene.glyph_atlas(),
            scene.image_atlas(),
        ) {
            Ok(()) => true,
            Err(err) => {
                self.note_failure(&err);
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
