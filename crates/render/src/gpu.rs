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
//! staging buffer, and CPU readback of the cleared pixels.
//!
//! On top of that, [`render_quads_offscreen`] runs a real graphics
//! pipeline: embedded hand-assembled SPIR-V shaders (no shader compiler
//! or build dependency), a render pass with premultiplied-alpha
//! blending, SDF rounded-rectangle quads matching the CPU
//! [`Painter`](crate::Painter)'s coverage model, and textured glyph
//! quads sampling an R8 alpha atlas through a combined image sampler.
//! [`GpuPresenter`] extends the same pipeline to real presentation:
//! a persistent instance/device/pipeline plus a Vulkan surface and
//! swapchain (`VK_KHR_xlib_surface` on X11, `VK_KHR_win32_surface` on
//! Windows, `VK_KHR_wayland_surface` when the caller supplies real
//! libwayland handles). Each frame is one batched draw of
//! [`GpuQuad`]s (SDF rounded rects, glyph-atlas quads, RGBA image
//! quads) into the acquired swapchain image, presented with vsync.
//! [`GpuPresenter::present_framebuffer`] uploads a CPU-composited
//! ARGB frame as an image texture and draws it as one full-screen
//! quad, which is how the app uses it today while its draw code still
//! paints into a framebuffer. Any failure (no loader, no device, no
//! present queue, surface lost) is reported as an error so the caller
//! falls back to CPU presentation; nothing here panics on a GPU-less
//! machine. On a machine with Mesa lavapipe this runs entirely on the
//! CPU through the Vulkan API, which is exactly what the tests and
//! the Xvfb verification exercise.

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
    #[cfg_attr(not(unix), allow(dead_code))]
    fn graphics_queue_family(&self) -> Option<u32> {
        self.queue_families
            .iter()
            .find(|q| q.supports_graphics() && q.queue_count > 0)
            .map(|q| q.index)
    }

    #[cfg_attr(not(unix), allow(dead_code))]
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

/// One quad for [`render_quads_offscreen`]. Coordinates are in pixels,
/// origin top-left, matching the CPU [`Painter`](crate::Painter).
/// Colors are straight (non-premultiplied) RGBA floats in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GpuQuad {
    /// Filled rounded rectangle, anti-aliased with the same signed
    /// distance coverage as `Painter::rounded_rect`
    /// (`clamp(0.5 - distance)`). `rect` is `[x, y, width, height]`;
    /// `radius` is clamped to half the smaller side.
    RoundedRect {
        rect: [f32; 4],
        radius: f32,
        color: [f32; 4],
    },
    /// Textured quad sampling the alpha atlas: the sampled alpha scales
    /// `color`'s alpha, exactly like blitting a glyph coverage bitmap.
    /// `uv` is `[u0, v0, u1, v1]` in atlas-normalized coordinates.
    Glyph {
        rect: [f32; 4],
        uv: [f32; 4],
        color: [f32; 4],
    },
    /// Textured quad sampling the RGBA image texture (see
    /// [`GpuImage`]); `color` tints it (premultiplied source-over).
    Image {
        rect: [f32; 4],
        uv: [f32; 4],
        color: [f32; 4],
    },
    /// Stroked rounded-rectangle border drawn inside `rect`, matching
    /// `Painter::border`: the stroke is centered on the path inset by
    /// `width / 2`, SDF ring coverage `clamp(0.5 - (|d| - width/2))`.
    Border {
        rect: [f32; 4],
        radius: f32,
        width: f32,
        color: [f32; 4],
    },
    /// Straight line segment with round caps, matching `Painter::line`
    /// (a capsule: an SDF rounded rect in segment-local coordinates).
    Line {
        from: [f32; 2],
        to: [f32; 2],
        width: f32,
        color: [f32; 4],
    },
    /// Vertical linear gradient inside a rounded rectangle, matching
    /// `Painter::rounded_rect_gradient` (per-vertex color interpolation
    /// gives the same per-row lerp at pixel centers).
    Gradient {
        rect: [f32; 4],
        radius: f32,
        top: [f32; 4],
        bottom: [f32; 4],
    },
    /// Soft drop shadow for a rounded rectangle, matching
    /// `Painter::shadow`: smoothstep falloff over `blur` px from the
    /// shape shifted by `offset`.
    Shadow {
        rect: [f32; 4],
        radius: f32,
        offset: [f32; 2],
        blur: f32,
        color: [f32; 4],
    },
}

/// A run of quads sharing one scissor (clip) rectangle, for
/// [`GpuPresenter::present_quads_batched`] /
/// [`render_quads_offscreen_batched`]. `clip` is `[x, y, width, height]`
/// in pixels (already intersected with the frame); quads are
/// `quads[start..start + count]` of the slice passed alongside.
/// Batches draw in order, so painter's-algorithm ordering across
/// different clips is preserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuadBatch {
    pub clip: [i32; 4],
    pub start: u32,
    pub count: u32,
}

/// An RGBA8 image uploaded as a sampled texture for
/// [`GpuQuad::Image`]. `rgba.len()` must equal `width * height * 4`,
/// row-major, straight alpha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Native window handles a [`GpuPresenter`] can create a Vulkan
/// surface for. Pointers are borrowed: the window must outlive the
/// presenter.
#[derive(Debug, Clone, Copy)]
pub enum NativeSurface {
    /// X11: `Display*` and the `Window` XID.
    Xlib {
        display: *mut std::ffi::c_void,
        window: u64,
    },
    /// Wayland: `wl_display*` and `wl_surface*` from libwayland.
    /// (The app's raw wire-protocol Wayland client has no such
    /// handles, so native Wayland sessions use CPU presentation or
    /// XWayland; see `docs/PERFORMANCE.md`.)
    Wayland {
        display: *mut std::ffi::c_void,
        surface: *mut std::ffi::c_void,
    },
    /// Windows: `HWND` and `HINSTANCE`.
    Win32 {
        hwnd: *mut std::ffi::c_void,
        hinstance: *mut std::ffi::c_void,
    },
}

/// An R8 alpha atlas (glyph coverage) uploaded as a sampled texture.
/// `alpha.len()` must equal `width * height`, row-major.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlyphAtlas {
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<u8>,
}

/// Result of [`render_quads_offscreen`]: same shape as [`ClearResult`],
/// straight-alpha RGBA8 pixels read back from the GPU frame.
pub type OffscreenRender = ClearResult;

/// Enumerate Vulkan physical devices. `Unsupported` when the loader or
/// any device is missing; never panics on a GPU-less machine.
pub fn probe() -> Result<Vec<DeviceInfo>> {
    imp::probe()
}

fn validate_size(width: u32, height: u32) -> Result<()> {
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
    Ok(())
}

fn validate_render_inputs(
    width: u32,
    height: u32,
    clear: [f32; 4],
    quads: &[GpuQuad],
    atlas: Option<&GlyphAtlas>,
    image: Option<&GpuImage>,
) -> Result<()> {
    validate_size(width, height)?;
    if clear.iter().any(|c| !c.is_finite()) {
        return Err(GpuError::InvalidInput("clear color is not finite".into()));
    }
    if quads.len() > 1_000_000 {
        return Err(GpuError::InvalidInput(format!(
            "{} quads exceeds the 1000000 exploration limit",
            quads.len()
        )));
    }
    let mut needs_atlas = false;
    let mut needs_image = false;
    for quad in quads {
        // (rect for size checks, one color for finiteness checks);
        // every other float field is checked in its arm.
        let finite = |values: &[f32]| values.iter().all(|c| c.is_finite());
        let rect_buf: &[f32; 4] = &[0.0, 0.0, 1.0, 1.0];
        let (rect, color) = match quad {
            GpuQuad::RoundedRect {
                rect,
                radius,
                color,
            } => {
                if !radius.is_finite() {
                    return Err(GpuError::InvalidInput("quad radius is not finite".into()));
                }
                (rect, color)
            }
            GpuQuad::Glyph { rect, uv, color } => {
                needs_atlas = true;
                if !finite(uv) {
                    return Err(GpuError::InvalidInput("glyph uv is not finite".into()));
                }
                (rect, color)
            }
            GpuQuad::Image { rect, uv, color } => {
                needs_image = true;
                if !finite(uv) {
                    return Err(GpuError::InvalidInput("image uv is not finite".into()));
                }
                (rect, color)
            }
            GpuQuad::Border {
                rect,
                radius,
                width,
                color,
            } => {
                if !finite(&[*radius, *width]) || *width < 0.0 {
                    return Err(GpuError::InvalidInput("border width is invalid".into()));
                }
                (rect, color)
            }
            GpuQuad::Line {
                from,
                to,
                width,
                color,
            } => {
                if !finite(from) || !finite(to) || !width.is_finite() || *width < 0.0 {
                    return Err(GpuError::InvalidInput("line values are invalid".into()));
                }
                // Size check below uses rect[2..4]; a line's extent is
                // derived, so hand it a synthetic non-negative size.
                (rect_buf, color)
            }
            GpuQuad::Gradient {
                rect,
                radius,
                top,
                bottom,
            } => {
                if !radius.is_finite() || !finite(bottom) {
                    return Err(GpuError::InvalidInput("gradient values are invalid".into()));
                }
                (rect, top)
            }
            GpuQuad::Shadow {
                rect,
                radius,
                offset,
                blur,
                color,
            } => {
                if !finite(&[*radius, *blur]) || !finite(offset) || *blur < 0.0 {
                    return Err(GpuError::InvalidInput("shadow values are invalid".into()));
                }
                (rect, color)
            }
        };
        if rect.iter().chain(color.iter()).any(|c| !c.is_finite()) {
            return Err(GpuError::InvalidInput("quad values are not finite".into()));
        }
        if rect[2] < 0.0 || rect[3] < 0.0 {
            return Err(GpuError::InvalidInput(format!(
                "quad size {}x{} is negative",
                rect[2], rect[3]
            )));
        }
    }
    if needs_atlas && atlas.is_none() {
        return Err(GpuError::InvalidInput(
            "glyph quads require a glyph atlas".into(),
        ));
    }
    if needs_image && image.is_none() {
        return Err(GpuError::InvalidInput(
            "image quads require an image texture".into(),
        ));
    }
    if let Some(image) = image {
        validate_size(image.width, image.height)?;
        let expected = (image.width as usize) * (image.height as usize) * 4;
        if image.rgba.len() != expected {
            return Err(GpuError::InvalidInput(format!(
                "image rgba has {} bytes, expected {expected} for {}x{}",
                image.rgba.len(),
                image.width,
                image.height
            )));
        }
    }
    if let Some(atlas) = atlas {
        validate_size(atlas.width, atlas.height)?;
        let expected = (atlas.width as usize) * (atlas.height as usize);
        if atlas.alpha.len() != expected {
            return Err(GpuError::InvalidInput(format!(
                "atlas alpha has {} bytes, expected {expected} for {}x{}",
                atlas.alpha.len(),
                atlas.width,
                atlas.height
            )));
        }
    }
    Ok(())
}

/// Vertex layout shared with the embedded shaders: position (px),
/// position relative to the quad center (px), half size (px), color,
/// uv, and `[radius, mode]` where mode 0 = SDF rounded rect, 1 = glyph.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(not(unix), allow(dead_code))]
struct Vertex {
    pos: [f32; 2],
    local: [f32; 2],
    half: [f32; 2],
    color: [f32; 4],
    uv: [f32; 2],
    params: [f32; 2],
}

/// Expand quads to a triangle list. SDF quads are inflated by 1px so the
/// anti-aliased fringe (coverage reaches 0 at 0.5px outside the edge)
/// is not clipped by the quad bounds; `local`/`half` still describe the
/// un-inflated shape so the fragment SDF is exact. Shadow quads inflate
/// by the blur radius instead. Modes: 0 SDF rounded rect, 1 glyph,
/// 2 image, 3 border ring (`uv.x` = half stroke width, local/half/
/// radius describe the stroke path), 4 shadow (`uv.x` = blur).
#[cfg_attr(not(unix), allow(dead_code))]
fn build_vertices(quads: &[GpuQuad]) -> Vec<Vertex> {
    // One quad's worth of vertices from explicit corners: each corner
    // is (pos, local, uv, color); `half`/`params` are shared.
    fn push_quad(
        vertices: &mut Vec<Vertex>,
        corners: [([f32; 2], [f32; 2], [f32; 2], [f32; 4]); 4],
        half: [f32; 2],
        params: [f32; 2],
    ) {
        for index in [0usize, 1, 2, 0, 2, 3] {
            let (pos, local, uv, color) = corners[index];
            vertices.push(Vertex {
                pos,
                local,
                half,
                color,
                uv,
                params,
            });
        }
    }
    // Axis-aligned quad over `rect` inflated by `inflate`, with
    // per-corner colors (TL, TR, BR, BL) and uv corners.
    #[allow(clippy::too_many_arguments)]
    fn push_rect(
        vertices: &mut Vec<Vertex>,
        rect: [f32; 4],
        inflate: f32,
        uv: [f32; 4],
        colors: [[f32; 4]; 4],
        half: [f32; 2],
        params: [f32; 2],
    ) {
        if rect[2] <= 0.0 || rect[3] <= 0.0 {
            // Degenerate quad: build_vertices always emits exactly 6
            // vertices per quad so QuadBatch ranges map to vertex
            // ranges by multiplication.
            push_quad(
                vertices,
                [([0.0; 2], [0.0; 2], [0.0; 2], [0.0; 4]); 4],
                [0.0; 2],
                [0.0, 0.0],
            );
            return;
        }
        let (x0, y0) = (rect[0] - inflate, rect[1] - inflate);
        let (x1, y1) = (rect[0] + rect[2] + inflate, rect[1] + rect[3] + inflate);
        let (cx, cy) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        let pos = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        let uvs = [
            [uv[0], uv[1]],
            [uv[2], uv[1]],
            [uv[2], uv[3]],
            [uv[0], uv[3]],
        ];
        let mut corners = [([0.0; 2], [0.0; 2], [0.0; 2], [0.0; 4]); 4];
        for i in 0..4 {
            corners[i] = (pos[i], [pos[i][0] - cx, pos[i][1] - cy], uvs[i], colors[i]);
        }
        push_quad(vertices, corners, half, params);
    }
    fn clamp_radius(rect: [f32; 4], radius: f32) -> f32 {
        radius.max(0.0).min(rect[2] / 2.0).min(rect[3] / 2.0)
    }

    let mut vertices = Vec::with_capacity(quads.len() * 6);
    for quad in quads {
        match *quad {
            GpuQuad::RoundedRect {
                rect,
                radius,
                color,
            } => {
                let r = clamp_radius(rect, radius);
                push_rect(
                    &mut vertices,
                    rect,
                    1.0,
                    [0.0; 4],
                    [color; 4],
                    [rect[2] / 2.0, rect[3] / 2.0],
                    [r, 0.0],
                );
            }
            GpuQuad::Glyph { rect, uv, color } => {
                push_rect(
                    &mut vertices,
                    rect,
                    0.0,
                    uv,
                    [color; 4],
                    [rect[2] / 2.0, rect[3] / 2.0],
                    [0.0, 1.0],
                );
            }
            GpuQuad::Image { rect, uv, color } => {
                push_rect(
                    &mut vertices,
                    rect,
                    0.0,
                    uv,
                    [color; 4],
                    [rect[2] / 2.0, rect[3] / 2.0],
                    [0.0, 2.0],
                );
            }
            GpuQuad::Border {
                rect,
                radius,
                width,
                color,
            } => {
                if width <= 0.0 {
                    push_quad(
                        &mut vertices,
                        [([0.0; 2], [0.0; 2], [0.0; 2], [0.0; 4]); 4],
                        [0.0; 2],
                        [0.0, 0.0],
                    );
                    continue;
                }
                // Mirror Painter::border: stroke centered on the path
                // inset by half the width.
                let half_w = width / 2.0;
                let r = clamp_radius(rect, radius);
                let path = [
                    rect[0] + half_w,
                    rect[1] + half_w,
                    rect[2] - width,
                    rect[3] - width,
                ];
                let path_r = (r - half_w).max(0.0);
                // Quad covers the path inflated past the stroke's
                // outer edge plus the AA fringe; local/half describe
                // the path, uv.x carries the half stroke width.
                push_rect(
                    &mut vertices,
                    path,
                    half_w + 1.0,
                    [half_w, 0.0, half_w, 0.0],
                    [color; 4],
                    [path[2] / 2.0, path[3] / 2.0],
                    [path_r, 3.0],
                );
            }
            GpuQuad::Line {
                from,
                to,
                width,
                color,
            } => {
                if width <= 0.0 {
                    push_quad(
                        &mut vertices,
                        [([0.0; 2], [0.0; 2], [0.0; 2], [0.0; 4]); 4],
                        [0.0; 2],
                        [0.0, 0.0],
                    );
                    continue;
                }
                // Capsule = rounded rect in segment-local space:
                // half = [len/2 + width/2, width/2], radius = width/2,
                // so the cap circles center on the segment endpoints.
                let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
                let len = (dx * dx + dy * dy).sqrt();
                let half_w = width / 2.0;
                let (ux, uy) = if len > 0.0 {
                    (dx / len, dy / len)
                } else {
                    (1.0, 0.0)
                };
                let (nx, ny) = (-uy, ux);
                let ext = half_w + 1.0; // cap radius + AA fringe
                let center = [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0];
                let half = [len / 2.0 + half_w, half_w];
                // Corners in local space: TL, TR, BR, BL where local
                // x runs along the segment, y across it.
                let local_corners = [
                    [-half[0] - ext, -ext],
                    [half[0] + ext, -ext],
                    [half[0] + ext, ext],
                    [-half[0] - ext, ext],
                ];
                let mut corners = [([0.0; 2], [0.0; 2], [0.0; 2], color); 4];
                for (i, local) in local_corners.iter().enumerate() {
                    corners[i].0 = [
                        center[0] + ux * local[0] + nx * local[1],
                        center[1] + uy * local[0] + ny * local[1],
                    ];
                    corners[i].1 = *local;
                }
                push_quad(&mut vertices, corners, half, [half_w, 0.0]);
            }
            GpuQuad::Gradient {
                rect,
                radius,
                top,
                bottom,
            } => {
                let r = clamp_radius(rect, radius);
                // The quad inflates 1px for the AA fringe; extrapolate
                // the corner colors by one pixel of slope so
                // interpolation at pixel centers matches the CPU
                // per-row lerp exactly.
                let slope = if rect[3] > 0.0 { 1.0 / rect[3] } else { 0.0 };
                let mut top_v = top;
                let mut bottom_v = bottom;
                for ch in 0..4 {
                    let d = (bottom[ch] - top[ch]) * slope;
                    top_v[ch] -= d;
                    bottom_v[ch] += d;
                }
                push_rect(
                    &mut vertices,
                    rect,
                    1.0,
                    [0.0; 4],
                    [top_v, top_v, bottom_v, bottom_v],
                    [rect[2] / 2.0, rect[3] / 2.0],
                    [r, 0.0],
                );
            }
            GpuQuad::Shadow {
                rect,
                radius,
                offset,
                blur,
                color,
            } => {
                if blur <= 0.0 {
                    push_quad(
                        &mut vertices,
                        [([0.0; 2], [0.0; 2], [0.0; 2], [0.0; 4]); 4],
                        [0.0; 2],
                        [0.0, 0.0],
                    );
                    continue;
                }
                let r = clamp_radius(rect, radius);
                let shifted = [rect[0] + offset[0], rect[1] + offset[1], rect[2], rect[3]];
                push_rect(
                    &mut vertices,
                    shifted,
                    blur,
                    [blur, 0.0, blur, 0.0],
                    [color; 4],
                    [rect[2] / 2.0, rect[3] / 2.0],
                    [r, 4.0],
                );
            }
        }
    }
    vertices
}

/// Render `quads` over `clear` into an offscreen RGBA8 image with the
/// Vulkan graphics pipeline and read the pixels back. Blending is
/// premultiplied source-over, matching
/// [`Color::blend_over`](foundation::Color::blend_over) up to 8-bit
/// quantization. `Unsupported` (never a panic) when there is no Vulkan
/// loader/device/graphics queue: callers fall back to the CPU painter.
pub fn render_quads_offscreen(
    width: u32,
    height: u32,
    clear: [f32; 4],
    quads: &[GpuQuad],
    atlas: Option<&GlyphAtlas>,
) -> Result<OffscreenRender> {
    render_quads_offscreen_image(width, height, clear, quads, atlas, None)
}

/// [`render_quads_offscreen`] with an RGBA image texture for
/// [`GpuQuad::Image`] quads.
pub fn render_quads_offscreen_image(
    width: u32,
    height: u32,
    clear: [f32; 4],
    quads: &[GpuQuad],
    atlas: Option<&GlyphAtlas>,
    image: Option<&GpuImage>,
) -> Result<OffscreenRender> {
    validate_render_inputs(width, height, clear, quads, atlas, image)?;
    imp::render_quads(width, height, clear, quads, None, atlas, image)
}

/// [`render_quads_offscreen_image`] with per-batch scissor clips
/// (see [`QuadBatch`]). Batches must partition `quads` in order.
pub fn render_quads_offscreen_batched(
    width: u32,
    height: u32,
    clear: [f32; 4],
    quads: &[GpuQuad],
    batches: &[QuadBatch],
    atlas: Option<&GlyphAtlas>,
    image: Option<&GpuImage>,
) -> Result<OffscreenRender> {
    validate_render_inputs(width, height, clear, quads, atlas, image)?;
    validate_batches(quads.len(), batches)?;
    imp::render_quads(width, height, clear, quads, Some(batches), atlas, image)
}

fn validate_batches(quad_count: usize, batches: &[QuadBatch]) -> Result<()> {
    // u64 cursor: quad_count can exceed u32::MAX in a hostile
    // call, and `next += count` must not overflow-panic.
    let mut next = 0u64;
    for batch in batches {
        if u64::from(batch.start) != next
            || batch
                .start
                .checked_add(batch.count)
                .is_none_or(|end| end as usize > quad_count)
        {
            return Err(GpuError::InvalidInput(format!(
                "quad batch start {} count {} does not partition {quad_count} quads",
                batch.start, batch.count
            )));
        }
        if batch.clip[2] < 0 || batch.clip[3] < 0 {
            return Err(GpuError::InvalidInput("quad batch clip is negative".into()));
        }
        next += u64::from(batch.count);
    }
    if next != quad_count as u64 {
        return Err(GpuError::InvalidInput(format!(
            "quad batches cover {next} of {quad_count} quads"
        )));
    }
    Ok(())
}

/// Persistent GPU presenter: surface + swapchain + pipeline, created
/// once and reused per frame. See the module docs.
pub struct GpuPresenter {
    inner: imp::Presenter,
}

impl GpuPresenter {
    /// Create a presenter for `surface` at `width`x`height`.
    /// `Unsupported` when Vulkan/presentation is unavailable; the
    /// caller keeps CPU presentation in that case.
    pub fn new(surface: NativeSurface, width: u32, height: u32) -> Result<Self> {
        validate_size(width, height)?;
        Ok(Self {
            inner: imp::Presenter::new(surface, width, height)?,
        })
    }

    pub fn device_name(&self) -> &str {
        self.inner.device_name()
    }

    /// Current swapchain extent (may differ from the requested size
    /// after a resize; the next present recreates the swapchain).
    pub fn extent(&self) -> (u32, u32) {
        self.inner.extent()
    }

    /// Present one batched quad frame. `width`/`height` are the
    /// window size the quads were laid out for; a mismatch with the
    /// swapchain extent triggers recreation.
    pub fn present_quads(
        &mut self,
        width: u32,
        height: u32,
        clear: [f32; 4],
        quads: &[GpuQuad],
        atlas: Option<&GlyphAtlas>,
        image: Option<&GpuImage>,
    ) -> Result<()> {
        validate_render_inputs(width, height, clear, quads, atlas, image)?;
        self.inner
            .present_quads(width, height, clear, quads, None, atlas, image)
    }

    /// Present one quad frame with per-batch scissor clips (see
    /// [`QuadBatch`]). This is the scene path the app uses: every UI
    /// surface is a quad, clips ride along as batches. Atlas/image
    /// textures whose bytes are unchanged since the previous frame
    /// are not re-uploaded.
    #[allow(clippy::too_many_arguments)]
    pub fn present_quads_batched(
        &mut self,
        width: u32,
        height: u32,
        clear: [f32; 4],
        quads: &[GpuQuad],
        batches: &[QuadBatch],
        atlas: Option<&GlyphAtlas>,
        image: Option<&GpuImage>,
    ) -> Result<()> {
        validate_render_inputs(width, height, clear, quads, atlas, image)?;
        validate_batches(quads.len(), batches)?;
        self.inner
            .present_quads(width, height, clear, quads, Some(batches), atlas, image)
    }

    /// Texture bytes uploaded by the most recent present (atlas +
    /// image, after unchanged-texture skipping; vertex data excluded).
    pub fn last_upload_bytes(&self) -> u64 {
        self.inner.last_upload_bytes()
    }

    /// Present a CPU-composited ARGB8888 framebuffer (`width*height`
    /// pixels) by uploading it as a texture and drawing one
    /// full-screen image quad through the swapchain.
    pub fn present_framebuffer(&mut self, pixels: &[u32], width: u32, height: u32) -> Result<()> {
        validate_size(width, height)?;
        if pixels.len() != (width as usize) * (height as usize) {
            return Err(GpuError::InvalidInput(format!(
                "framebuffer has {} pixels, expected {} for {width}x{height}",
                pixels.len(),
                (width as usize) * (height as usize)
            )));
        }
        self.inner.present_framebuffer(pixels, width, height)
    }
}

/// Clear an offscreen RGBA8 image to `color` (linear float components,
/// clamped by the UNORM conversion) on the first suitable device and
/// read the pixels back. This is the GPU smoke test: if it returns
/// pixels matching `color`, loader, driver, memory, command submission
/// and readback all work.
pub fn clear_offscreen(width: u32, height: u32, color: [f32; 4]) -> Result<ClearResult> {
    validate_size(width, height)?;
    imp::clear_offscreen(width, height, color)
}

// ---- Embedded shaders -------------------------------------------------
//
// Hand-assembled SPIR-V 1.0 (no glslangValidator/shader compiler in the
// build; the words below are the whole shader). GLSL equivalents:
//
// Vertex:
//   layout(location=0) in vec2 pos;      // pixels, origin top-left
//   layout(location=1) in vec2 local;    // pos relative to quad center
//   layout(location=2) in vec2 half;     // quad half size
//   layout(location=3) in vec4 color;
//   layout(location=4) in vec2 uv;
//   layout(location=5) in vec2 params;   // x = radius, y = mode
//   layout(push_constant) uniform Push { vec2 viewport; } push;
//   layout(location=0) out vec2 v_local; // ... 1 half, 2 color, 3 uv,
//                                        //     4 params, passed through
//   void main() {
//       vec2 ndc = pos / push.viewport * 2.0 - 1.0;
//       gl_Position = vec4(ndc, 0.0, 1.0);
//       v_local = local; v_half = half; v_color = color;
//       v_uv = uv; v_params = params;
//   }
//
// Fragment (premultiplied output; blend state is ONE /
// ONE_MINUS_SRC_ALPHA for both color and alpha). Assembled offline
// with spirv-as from the assembly kept in
// `crates/render/src/shaders/quad.frag.spvasm`; the build itself
// needs no shader compiler. GLSL equivalent:
//   layout(set=0, binding=0) uniform sampler2D atlas;
//   layout(location=0) out vec4 out_color;
//   void main() {
//       vec2 q = abs(v_local) - (v_half - v_params.x);
//       float d = length(max(q, 0.0))
//               + min(max(q.x, q.y), 0.0) - v_params.x;
//       float factor;
//       if (v_params.y < 0.5) {           // SDF rounded rect / line
//           factor = clamp(0.5 - d, 0.0, 1.0);
//       } else if (v_params.y < 1.5) {    // glyph coverage
//           factor = texture(atlas, v_uv).r;
//       } else if (v_params.y < 2.5) {    // RGBA image texture
//           vec4 tex = texture(atlas, v_uv);
//           float a = tex.a * v_color.a;
//           out_color = vec4(tex.rgb * a * v_color.rgb, a);
//           return;
//       } else if (v_params.y < 3.5) {    // border ring, uv.x = half width
//           factor = clamp(0.5 - (abs(d) - v_uv.x), 0.0, 1.0);
//       } else {                          // shadow, uv.x = blur
//           float t = clamp(1.0 - d / v_uv.x, 0.0, 1.0);
//           factor = t * t * (3.0 - 2.0 * t);
//       }
//       float alpha = v_color.a * factor;
//       out_color = vec4(v_color.rgb * alpha, alpha);
//   }
//
#[cfg_attr(not(unix), allow(dead_code))]
const VERT_SPV: &[u32] = &[
    0x07230203, 0x00010000, 0x00000000, 0x0000003c, 0x00000000, 0x00020011, 0x00000001, 0x0003000e,
    0x00000000, 0x00000001, 0x0011000f, 0x00000000, 0x00000024, 0x6e69616d, 0x00000000, 0x00000017,
    0x00000018, 0x00000019, 0x0000001a, 0x0000001b, 0x0000001c, 0x0000001d, 0x0000001e, 0x0000001f,
    0x00000020, 0x00000021, 0x00000022, 0x00040047, 0x00000017, 0x0000001e, 0x00000000, 0x00040047,
    0x00000018, 0x0000001e, 0x00000001, 0x00040047, 0x00000019, 0x0000001e, 0x00000002, 0x00040047,
    0x0000001a, 0x0000001e, 0x00000003, 0x00040047, 0x0000001b, 0x0000001e, 0x00000004, 0x00040047,
    0x0000001c, 0x0000001e, 0x00000005, 0x00040047, 0x0000001d, 0x0000001e, 0x00000000, 0x00040047,
    0x0000001e, 0x0000001e, 0x00000001, 0x00040047, 0x0000001f, 0x0000001e, 0x00000002, 0x00040047,
    0x00000020, 0x0000001e, 0x00000003, 0x00040047, 0x00000021, 0x0000001e, 0x00000004, 0x00040047,
    0x00000022, 0x0000000b, 0x00000000, 0x00030047, 0x0000000e, 0x00000002, 0x00050048, 0x0000000e,
    0x00000000, 0x00000023, 0x00000000, 0x00020013, 0x00000001, 0x00030016, 0x00000003, 0x00000020,
    0x00040017, 0x00000004, 0x00000003, 0x00000002, 0x00040017, 0x00000006, 0x00000003, 0x00000004,
    0x00040020, 0x00000007, 0x00000001, 0x00000004, 0x00040020, 0x00000008, 0x00000001, 0x00000006,
    0x00040020, 0x00000009, 0x00000003, 0x00000004, 0x00040020, 0x0000000a, 0x00000003, 0x00000006,
    0x00040015, 0x0000000c, 0x00000020, 0x00000000, 0x0003001e, 0x0000000e, 0x00000004, 0x00040020,
    0x0000000f, 0x00000009, 0x0000000e, 0x00040020, 0x0000000d, 0x00000009, 0x00000004, 0x0004002b,
    0x0000000c, 0x00000010, 0x00000000, 0x0004002b, 0x00000003, 0x00000011, 0x00000000, 0x0004002b,
    0x00000003, 0x00000012, 0x3f800000, 0x0004002b, 0x00000003, 0x00000013, 0x40000000, 0x0005002c,
    0x00000004, 0x00000014, 0x00000013, 0x00000013, 0x0005002c, 0x00000004, 0x00000015, 0x00000012,
    0x00000012, 0x00030021, 0x00000016, 0x00000001, 0x0004003b, 0x00000007, 0x00000017, 0x00000001,
    0x0004003b, 0x00000007, 0x00000018, 0x00000001, 0x0004003b, 0x00000007, 0x00000019, 0x00000001,
    0x0004003b, 0x00000008, 0x0000001a, 0x00000001, 0x0004003b, 0x00000007, 0x0000001b, 0x00000001,
    0x0004003b, 0x00000007, 0x0000001c, 0x00000001, 0x0004003b, 0x00000009, 0x0000001d, 0x00000003,
    0x0004003b, 0x00000009, 0x0000001e, 0x00000003, 0x0004003b, 0x0000000a, 0x0000001f, 0x00000003,
    0x0004003b, 0x00000009, 0x00000020, 0x00000003, 0x0004003b, 0x00000009, 0x00000021, 0x00000003,
    0x0004003b, 0x0000000a, 0x00000022, 0x00000003, 0x0004003b, 0x0000000f, 0x00000023, 0x00000009,
    0x00050036, 0x00000001, 0x00000024, 0x00000000, 0x00000016, 0x000200f8, 0x00000025, 0x0004003d,
    0x00000004, 0x00000026, 0x00000017, 0x00050041, 0x0000000d, 0x00000027, 0x00000023, 0x00000010,
    0x0004003d, 0x00000004, 0x00000028, 0x00000027, 0x00050088, 0x00000004, 0x00000029, 0x00000026,
    0x00000028, 0x00050085, 0x00000004, 0x0000002a, 0x00000029, 0x00000014, 0x00050083, 0x00000004,
    0x0000002b, 0x0000002a, 0x00000015, 0x00050051, 0x00000003, 0x0000002c, 0x0000002b, 0x00000000,
    0x00050051, 0x00000003, 0x0000002d, 0x0000002b, 0x00000001, 0x00070050, 0x00000006, 0x0000002e,
    0x0000002c, 0x0000002d, 0x00000011, 0x00000012, 0x0003003e, 0x00000022, 0x0000002e, 0x0004003d,
    0x00000004, 0x0000002f, 0x00000018, 0x0003003e, 0x0000001d, 0x0000002f, 0x0004003d, 0x00000004,
    0x00000030, 0x00000019, 0x0003003e, 0x0000001e, 0x00000030, 0x0004003d, 0x00000006, 0x00000031,
    0x0000001a, 0x0003003e, 0x0000001f, 0x00000031, 0x0004003d, 0x00000004, 0x00000032, 0x0000001b,
    0x0003003e, 0x00000020, 0x00000032, 0x0004003d, 0x00000004, 0x00000033, 0x0000001c, 0x0003003e,
    0x00000021, 0x00000033, 0x000100fd, 0x00010038,
];

#[cfg_attr(not(unix), allow(dead_code))]
const FRAG_SPV: &[u32] = &[
    0x07230203, 0x00010000, 0x00070000, 0x00000063, 0x00000000, 0x00020011, 0x00000001, 0x0006000b,
    0x00000001, 0x4c534c47, 0x6474732e, 0x3035342e, 0x00000000, 0x0003000e, 0x00000000, 0x00000001,
    0x000b000f, 0x00000004, 0x00000002, 0x6e69616d, 0x00000000, 0x00000003, 0x00000004, 0x00000005,
    0x00000006, 0x00000007, 0x00000008, 0x00030010, 0x00000002, 0x00000007, 0x00040047, 0x00000003,
    0x0000001e, 0x00000000, 0x00040047, 0x00000004, 0x0000001e, 0x00000001, 0x00040047, 0x00000005,
    0x0000001e, 0x00000002, 0x00040047, 0x00000006, 0x0000001e, 0x00000003, 0x00040047, 0x00000007,
    0x0000001e, 0x00000004, 0x00040047, 0x00000008, 0x0000001e, 0x00000000, 0x00040047, 0x00000009,
    0x00000022, 0x00000000, 0x00040047, 0x00000009, 0x00000021, 0x00000000, 0x00020013, 0x0000000a,
    0x00020014, 0x0000000b, 0x00030016, 0x0000000c, 0x00000020, 0x00040017, 0x0000000d, 0x0000000c,
    0x00000002, 0x00040017, 0x0000000e, 0x0000000c, 0x00000003, 0x00040017, 0x0000000f, 0x0000000c,
    0x00000004, 0x00040017, 0x00000010, 0x0000000b, 0x00000004, 0x00040020, 0x00000011, 0x00000001,
    0x0000000d, 0x00040020, 0x00000012, 0x00000001, 0x0000000f, 0x00040020, 0x00000013, 0x00000003,
    0x0000000f, 0x00090019, 0x00000014, 0x0000000c, 0x00000001, 0x00000000, 0x00000000, 0x00000000,
    0x00000001, 0x00000000, 0x0003001b, 0x00000015, 0x00000014, 0x00040020, 0x00000016, 0x00000000,
    0x00000015, 0x0004002b, 0x0000000c, 0x00000017, 0x00000000, 0x0004002b, 0x0000000c, 0x00000018,
    0x3f000000, 0x0004002b, 0x0000000c, 0x00000019, 0x3f800000, 0x0004002b, 0x0000000c, 0x0000001a,
    0x3fc00000, 0x0004002b, 0x0000000c, 0x0000001b, 0x40200000, 0x0004002b, 0x0000000c, 0x0000001c,
    0x40600000, 0x0004002b, 0x0000000c, 0x0000001d, 0x40400000, 0x0004002b, 0x0000000c, 0x0000001e,
    0x40000000, 0x0005002c, 0x0000000d, 0x0000001f, 0x00000017, 0x00000017, 0x00030021, 0x00000020,
    0x0000000a, 0x0004003b, 0x00000011, 0x00000003, 0x00000001, 0x0004003b, 0x00000011, 0x00000004,
    0x00000001, 0x0004003b, 0x00000012, 0x00000005, 0x00000001, 0x0004003b, 0x00000011, 0x00000006,
    0x00000001, 0x0004003b, 0x00000011, 0x00000007, 0x00000001, 0x0004003b, 0x00000013, 0x00000008,
    0x00000003, 0x0004003b, 0x00000016, 0x00000009, 0x00000000, 0x00050036, 0x0000000a, 0x00000002,
    0x00000000, 0x00000020, 0x000200f8, 0x00000021, 0x0004003d, 0x00000015, 0x00000022, 0x00000009,
    0x0004003d, 0x0000000d, 0x00000023, 0x00000006, 0x00050057, 0x0000000f, 0x00000024, 0x00000022,
    0x00000023, 0x0004003d, 0x0000000d, 0x00000025, 0x00000007, 0x00050051, 0x0000000c, 0x00000026,
    0x00000025, 0x00000000, 0x00050051, 0x0000000c, 0x00000027, 0x00000025, 0x00000001, 0x0004003d,
    0x0000000d, 0x00000028, 0x00000003, 0x0006000c, 0x0000000d, 0x00000029, 0x00000001, 0x00000004,
    0x00000028, 0x0004003d, 0x0000000d, 0x0000002a, 0x00000004, 0x00050050, 0x0000000d, 0x0000002b,
    0x00000026, 0x00000026, 0x00050083, 0x0000000d, 0x0000002c, 0x0000002a, 0x0000002b, 0x00050083,
    0x0000000d, 0x0000002d, 0x00000029, 0x0000002c, 0x0007000c, 0x0000000d, 0x0000002e, 0x00000001,
    0x00000028, 0x0000002d, 0x0000001f, 0x00050094, 0x0000000c, 0x0000002f, 0x0000002e, 0x0000002e,
    0x0006000c, 0x0000000c, 0x00000030, 0x00000001, 0x0000001f, 0x0000002f, 0x00050051, 0x0000000c,
    0x00000031, 0x0000002d, 0x00000000, 0x00050051, 0x0000000c, 0x00000032, 0x0000002d, 0x00000001,
    0x0007000c, 0x0000000c, 0x00000033, 0x00000001, 0x00000028, 0x00000031, 0x00000032, 0x0007000c,
    0x0000000c, 0x00000034, 0x00000001, 0x00000025, 0x00000033, 0x00000017, 0x00050081, 0x0000000c,
    0x00000035, 0x00000030, 0x00000034, 0x00050083, 0x0000000c, 0x00000036, 0x00000035, 0x00000026,
    0x00050083, 0x0000000c, 0x00000037, 0x00000018, 0x00000036, 0x0008000c, 0x0000000c, 0x00000038,
    0x00000001, 0x0000002b, 0x00000037, 0x00000017, 0x00000019, 0x00050051, 0x0000000c, 0x00000039,
    0x00000024, 0x00000000, 0x00050051, 0x0000000c, 0x0000003a, 0x00000023, 0x00000000, 0x0007000c,
    0x0000000c, 0x0000003b, 0x00000001, 0x00000028, 0x0000003a, 0x00000018, 0x0006000c, 0x0000000c,
    0x0000003c, 0x00000001, 0x00000004, 0x00000036, 0x00050083, 0x0000000c, 0x0000003d, 0x0000003c,
    0x0000003b, 0x00050083, 0x0000000c, 0x0000003e, 0x00000018, 0x0000003d, 0x0008000c, 0x0000000c,
    0x0000003f, 0x00000001, 0x0000002b, 0x0000003e, 0x00000017, 0x00000019, 0x00050088, 0x0000000c,
    0x00000040, 0x00000036, 0x0000003b, 0x00050083, 0x0000000c, 0x00000041, 0x00000019, 0x00000040,
    0x0008000c, 0x0000000c, 0x00000042, 0x00000001, 0x0000002b, 0x00000041, 0x00000017, 0x00000019,
    0x00050085, 0x0000000c, 0x00000043, 0x00000042, 0x00000042, 0x00050085, 0x0000000c, 0x00000044,
    0x0000001e, 0x00000042, 0x00050083, 0x0000000c, 0x00000045, 0x0000001d, 0x00000044, 0x00050085,
    0x0000000c, 0x00000046, 0x00000043, 0x00000045, 0x000500b8, 0x0000000b, 0x00000047, 0x00000027,
    0x00000018, 0x000500b8, 0x0000000b, 0x00000048, 0x00000027, 0x0000001a, 0x000500b8, 0x0000000b,
    0x00000049, 0x00000027, 0x0000001c, 0x000600a9, 0x0000000c, 0x0000004a, 0x00000049, 0x0000003f,
    0x00000046, 0x000600a9, 0x0000000c, 0x0000004b, 0x00000048, 0x00000039, 0x0000004a, 0x000600a9,
    0x0000000c, 0x0000004c, 0x00000047, 0x00000038, 0x0000004b, 0x0004003d, 0x0000000f, 0x0000004d,
    0x00000005, 0x00050051, 0x0000000c, 0x0000004e, 0x0000004d, 0x00000003, 0x00050085, 0x0000000c,
    0x0000004f, 0x0000004e, 0x0000004c, 0x00050051, 0x0000000c, 0x00000050, 0x0000004d, 0x00000000,
    0x00050051, 0x0000000c, 0x00000051, 0x0000004d, 0x00000001, 0x00050051, 0x0000000c, 0x00000052,
    0x0000004d, 0x00000002, 0x00050085, 0x0000000c, 0x00000053, 0x00000050, 0x0000004f, 0x00050085,
    0x0000000c, 0x00000054, 0x00000051, 0x0000004f, 0x00050085, 0x0000000c, 0x00000055, 0x00000052,
    0x0000004f, 0x00070050, 0x0000000f, 0x00000056, 0x00000053, 0x00000054, 0x00000055, 0x0000004f,
    0x0008004f, 0x0000000e, 0x00000057, 0x00000024, 0x00000024, 0x00000000, 0x00000001, 0x00000002,
    0x00050051, 0x0000000c, 0x00000058, 0x00000024, 0x00000003, 0x00050085, 0x0000000c, 0x00000059,
    0x00000058, 0x0000004e, 0x0005008e, 0x0000000e, 0x0000005a, 0x00000057, 0x00000059, 0x0008004f,
    0x0000000e, 0x0000005b, 0x0000004d, 0x0000004d, 0x00000000, 0x00000001, 0x00000002, 0x00050085,
    0x0000000e, 0x0000005c, 0x0000005a, 0x0000005b, 0x00050050, 0x0000000f, 0x0000005d, 0x0000005c,
    0x00000059, 0x000500be, 0x0000000b, 0x0000005e, 0x00000027, 0x0000001a, 0x000500b8, 0x0000000b,
    0x0000005f, 0x00000027, 0x0000001b, 0x000500a7, 0x0000000b, 0x00000060, 0x0000005e, 0x0000005f,
    0x00070050, 0x00000010, 0x00000061, 0x00000060, 0x00000060, 0x00000060, 0x00000060, 0x000600a9,
    0x0000000f, 0x00000062, 0x00000061, 0x0000005d, 0x00000056, 0x0003003e, 0x00000008, 0x00000062,
    0x000100fd, 0x00010038,
];

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::{
        ClearResult, DeviceInfo, GlyphAtlas, GpuError, GpuImage, GpuQuad, NativeSurface, QuadBatch,
        Result,
    };

    pub struct Presenter;
    impl Presenter {
        pub fn new(_s: NativeSurface, _w: u32, _h: u32) -> Result<Self> {
            Err(GpuError::Unsupported(
                "no Vulkan backend for this OS".into(),
            ))
        }
        pub fn device_name(&self) -> &str {
            ""
        }
        pub fn extent(&self) -> (u32, u32) {
            (0, 0)
        }
        pub fn last_upload_bytes(&self) -> u64 {
            0
        }
        #[allow(clippy::too_many_arguments)]
        pub fn present_quads(
            &mut self,
            _w: u32,
            _h: u32,
            _c: [f32; 4],
            _q: &[GpuQuad],
            _b: Option<&[QuadBatch]>,
            _a: Option<&GlyphAtlas>,
            _i: Option<&GpuImage>,
        ) -> Result<()> {
            Err(GpuError::Unsupported(
                "no Vulkan backend for this OS".into(),
            ))
        }
        pub fn present_framebuffer(&mut self, _p: &[u32], _w: u32, _h: u32) -> Result<()> {
            Err(GpuError::Unsupported(
                "no Vulkan backend for this OS".into(),
            ))
        }
    }

    pub fn probe() -> Result<Vec<DeviceInfo>> {
        Err(GpuError::Unsupported(
            "dynamic Vulkan loading is only implemented on Unix/Windows".into(),
        ))
    }

    pub fn clear_offscreen(_w: u32, _h: u32, _c: [f32; 4]) -> Result<ClearResult> {
        Err(GpuError::Unsupported(
            "dynamic Vulkan loading is only implemented on Unix/Windows".into(),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_quads(
        _w: u32,
        _h: u32,
        _clear: [f32; 4],
        _quads: &[GpuQuad],
        _batches: Option<&[QuadBatch]>,
        _atlas: Option<&GlyphAtlas>,
        _image: Option<&GpuImage>,
    ) -> Result<ClearResult> {
        Err(GpuError::Unsupported(
            "dynamic Vulkan loading is only implemented on Unix/Windows".into(),
        ))
    }
}

#[cfg(any(unix, windows))]
mod imp {
    use super::{
        build_vertices, ClearResult, DeviceInfo, GlyphAtlas, GpuError, GpuImage, GpuQuad,
        NativeSurface, QuadBatch, QueueFamilyInfo, Result, Vertex, FRAG_SPV, VERT_SPV,
    };
    use std::ffi::{c_char, c_void, CString};
    use std::ptr;

    // ---- dlopen -------------------------------------------------------

    #[cfg(unix)]
    const RTLD_NOW: i32 = 2;
    #[cfg(unix)]
    const RTLD_LOCAL: i32 = 0;

    #[cfg(unix)]
    extern "C" {
        fn dlopen(filename: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> i32;
    }
    #[cfg(windows)]
    extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    struct Library(*mut c_void);

    impl Library {
        fn open() -> Result<Library> {
            #[cfg(unix)]
            {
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
            #[cfg(windows)]
            {
                let wide: Vec<u16> = "vulkan-1.dll\0".encode_utf16().collect();
                let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
                if handle.is_null() {
                    Err(GpuError::Unsupported(
                        "vulkan-1.dll could not be loaded".into(),
                    ))
                } else {
                    Ok(Library(handle))
                }
            }
        }

        fn symbol<T>(&self, name: &str) -> Result<T> {
            let cname = CString::new(name).expect("static name");
            #[cfg(unix)]
            let ptr = unsafe { dlsym(self.0, cname.as_ptr()) };
            #[cfg(windows)]
            let ptr = unsafe { GetProcAddress(self.0, cname.as_ptr()) };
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
            #[cfg(unix)]
            unsafe {
                dlclose(self.0)
            };
            #[cfg(windows)]
            unsafe {
                FreeLibrary(self.0)
            };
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

    #[repr(C)]
    struct MappedMemoryRange {
        s_type: u32,
        p_next: *const c_void,
        memory: Handle,
        offset: u64,
        size: u64,
    }

    #[repr(C)]
    struct ImageViewCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        image: Handle,
        view_type: u32,
        format: u32,
        components: [u32; 4],
        subresource_range: ImageSubresourceRange,
    }

    #[repr(C)]
    struct ShaderModuleCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        code_size: usize,
        p_code: *const u32,
    }

    #[repr(C)]
    struct PipelineShaderStageCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        stage: u32,
        module: Handle,
        p_name: *const c_char,
        p_specialization_info: *const c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VertexInputBindingDescription {
        binding: u32,
        stride: u32,
        input_rate: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VertexInputAttributeDescription {
        location: u32,
        binding: u32,
        format: u32,
        offset: u32,
    }

    #[repr(C)]
    struct PipelineVertexInputStateCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        vertex_binding_description_count: u32,
        p_vertex_binding_descriptions: *const VertexInputBindingDescription,
        vertex_attribute_description_count: u32,
        p_vertex_attribute_descriptions: *const VertexInputAttributeDescription,
    }

    #[repr(C)]
    struct PipelineInputAssemblyStateCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        topology: u32,
        primitive_restart_enable: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Viewport {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        min_depth: f32,
        max_depth: f32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect2D {
        offset: [i32; 2],
        extent: [u32; 2],
    }

    #[repr(C)]
    struct PipelineViewportStateCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        viewport_count: u32,
        p_viewports: *const Viewport,
        scissor_count: u32,
        p_scissors: *const Rect2D,
    }

    #[repr(C)]
    struct PipelineRasterizationStateCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        depth_clamp_enable: u32,
        rasterizer_discard_enable: u32,
        polygon_mode: u32,
        cull_mode: u32,
        front_face: u32,
        depth_bias_enable: u32,
        depth_bias_constant_factor: f32,
        depth_bias_clamp: f32,
        depth_bias_slope_factor: f32,
        line_width: f32,
    }

    #[repr(C)]
    struct PipelineMultisampleStateCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        rasterization_samples: u32,
        sample_shading_enable: u32,
        min_sample_shading: f32,
        p_sample_mask: *const u32,
        alpha_to_coverage_enable: u32,
        alpha_to_one_enable: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct StencilOpState {
        fail_op: u32,
        pass_op: u32,
        depth_fail_op: u32,
        compare_op: u32,
        compare_mask: u32,
        write_mask: u32,
        reference: u32,
    }

    #[repr(C)]
    struct PipelineDepthStencilStateCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        depth_test_enable: u32,
        depth_write_enable: u32,
        depth_compare_op: u32,
        depth_bounds_test_enable: u32,
        stencil_test_enable: u32,
        front: StencilOpState,
        back: StencilOpState,
        min_depth_bounds: f32,
        max_depth_bounds: f32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PipelineColorBlendAttachmentState {
        blend_enable: u32,
        src_color_blend_factor: u32,
        dst_color_blend_factor: u32,
        color_blend_op: u32,
        src_alpha_blend_factor: u32,
        dst_alpha_blend_factor: u32,
        alpha_blend_op: u32,
        color_write_mask: u32,
    }

    #[repr(C)]
    struct PipelineColorBlendStateCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        logic_op_enable: u32,
        logic_op: u32,
        attachment_count: u32,
        p_attachments: *const PipelineColorBlendAttachmentState,
        blend_constants: [f32; 4],
    }

    #[repr(C)]
    struct GraphicsPipelineCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        stage_count: u32,
        p_stages: *const PipelineShaderStageCreateInfo,
        p_vertex_input_state: *const PipelineVertexInputStateCreateInfo,
        p_input_assembly_state: *const PipelineInputAssemblyStateCreateInfo,
        p_tessellation_state: *const c_void,
        p_viewport_state: *const PipelineViewportStateCreateInfo,
        p_rasterization_state: *const PipelineRasterizationStateCreateInfo,
        p_multisample_state: *const PipelineMultisampleStateCreateInfo,
        p_depth_stencil_state: *const PipelineDepthStencilStateCreateInfo,
        p_color_blend_state: *const PipelineColorBlendStateCreateInfo,
        p_dynamic_state: *const c_void,
        layout: Handle,
        render_pass: Handle,
        subpass: u32,
        base_pipeline_handle: Handle,
        base_pipeline_index: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PushConstantRange {
        stage_flags: u32,
        offset: u32,
        size: u32,
    }

    #[repr(C)]
    struct PipelineLayoutCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        set_layout_count: u32,
        p_set_layouts: *const Handle,
        push_constant_range_count: u32,
        p_push_constant_ranges: *const PushConstantRange,
    }

    #[repr(C)]
    struct SamplerCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        mag_filter: u32,
        min_filter: u32,
        mipmap_mode: u32,
        address_mode_u: u32,
        address_mode_v: u32,
        address_mode_w: u32,
        mip_lod_bias: f32,
        anisotropy_enable: u32,
        max_anisotropy: f32,
        compare_enable: u32,
        compare_op: u32,
        min_lod: f32,
        max_lod: f32,
        border_color: u32,
        unnormalized_coordinates: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DescriptorSetLayoutBinding {
        binding: u32,
        descriptor_type: u32,
        descriptor_count: u32,
        stage_flags: u32,
        p_immutable_samplers: *const Handle,
    }

    #[repr(C)]
    struct DescriptorSetLayoutCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        binding_count: u32,
        p_bindings: *const DescriptorSetLayoutBinding,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DescriptorPoolSize {
        descriptor_type: u32,
        descriptor_count: u32,
    }

    #[repr(C)]
    struct DescriptorPoolCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        max_sets: u32,
        pool_size_count: u32,
        p_pool_sizes: *const DescriptorPoolSize,
    }

    #[repr(C)]
    struct DescriptorSetAllocateInfo {
        s_type: u32,
        p_next: *const c_void,
        descriptor_pool: Handle,
        descriptor_set_count: u32,
        p_set_layouts: *const Handle,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DescriptorImageInfo {
        sampler: Handle,
        image_view: Handle,
        image_layout: u32,
    }

    #[repr(C)]
    struct WriteDescriptorSet {
        s_type: u32,
        p_next: *const c_void,
        dst_set: Handle,
        dst_binding: u32,
        dst_array_element: u32,
        descriptor_count: u32,
        descriptor_type: u32,
        p_image_info: *const DescriptorImageInfo,
        p_buffer_info: *const c_void,
        p_texel_buffer_view: *const Handle,
    }

    #[repr(C)]
    struct FramebufferCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        render_pass: Handle,
        attachment_count: u32,
        p_attachments: *const Handle,
        width: u32,
        height: u32,
        layers: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AttachmentDescription {
        flags: u32,
        format: u32,
        samples: u32,
        load_op: u32,
        store_op: u32,
        stencil_load_op: u32,
        stencil_store_op: u32,
        initial_layout: u32,
        final_layout: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AttachmentReference {
        attachment: u32,
        layout: u32,
    }

    #[repr(C)]
    struct SubpassDescription {
        flags: u32,
        pipeline_bind_point: u32,
        input_attachment_count: u32,
        p_input_attachments: *const AttachmentReference,
        color_attachment_count: u32,
        p_color_attachments: *const AttachmentReference,
        p_resolve_attachments: *const AttachmentReference,
        p_depth_stencil_attachment: *const AttachmentReference,
        preserve_attachment_count: u32,
        p_preserve_attachments: *const u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SubpassDependency {
        src_subpass: u32,
        dst_subpass: u32,
        src_stage_mask: u32,
        dst_stage_mask: u32,
        src_access_mask: u32,
        dst_access_mask: u32,
        dependency_flags: u32,
    }

    #[repr(C)]
    struct RenderPassCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        attachment_count: u32,
        p_attachments: *const AttachmentDescription,
        subpass_count: u32,
        p_subpasses: *const SubpassDescription,
        dependency_count: u32,
        p_dependencies: *const SubpassDependency,
    }

    #[repr(C)]
    struct RenderPassBeginInfo {
        s_type: u32,
        p_next: *const c_void,
        render_pass: Handle,
        framebuffer: Handle,
        render_area: Rect2D,
        clear_value_count: u32,
        p_clear_values: *const [f32; 4],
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
    const ST_MAPPED_MEMORY_RANGE: u32 = 6;
    const ST_IMAGE_VIEW_CREATE_INFO: u32 = 15;
    const ST_SHADER_MODULE_CREATE_INFO: u32 = 16;
    const ST_PIPELINE_SHADER_STAGE_CREATE_INFO: u32 = 18;
    const ST_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO: u32 = 19;
    const ST_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO: u32 = 20;
    const ST_PIPELINE_VIEWPORT_STATE_CREATE_INFO: u32 = 22;
    const ST_PIPELINE_RASTERIZATION_STATE_CREATE_INFO: u32 = 23;
    const ST_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO: u32 = 24;
    const ST_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO: u32 = 25;
    const ST_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO: u32 = 26;
    const ST_GRAPHICS_PIPELINE_CREATE_INFO: u32 = 28;
    const ST_PIPELINE_LAYOUT_CREATE_INFO: u32 = 30;
    const ST_SAMPLER_CREATE_INFO: u32 = 31;
    const ST_DESCRIPTOR_SET_LAYOUT_CREATE_INFO: u32 = 32;
    const ST_DESCRIPTOR_POOL_CREATE_INFO: u32 = 33;
    const ST_DESCRIPTOR_SET_ALLOCATE_INFO: u32 = 34;
    const ST_WRITE_DESCRIPTOR_SET: u32 = 35;
    const ST_FRAMEBUFFER_CREATE_INFO: u32 = 37;
    const ST_RENDER_PASS_CREATE_INFO: u32 = 38;
    const ST_COMMAND_POOL_CREATE_INFO: u32 = 39;
    const ST_COMMAND_BUFFER_ALLOCATE_INFO: u32 = 40;
    const ST_COMMAND_BUFFER_BEGIN_INFO: u32 = 42;
    const ST_RENDER_PASS_BEGIN_INFO: u32 = 43;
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

    // Pipeline / render-pass constants.
    const FORMAT_R8_UNORM: u32 = 9;
    const FORMAT_R32G32_SFLOAT: u32 = 103;
    const FORMAT_R32G32B32A32_SFLOAT: u32 = 109;
    const IMAGE_VIEW_TYPE_2D: u32 = 1;
    const IMAGE_USAGE_SAMPLED: u32 = 0x4;
    const IMAGE_USAGE_COLOR_ATTACHMENT: u32 = 0x10;
    const BUFFER_USAGE_TRANSFER_SRC: u32 = 0x1;
    const BUFFER_USAGE_VERTEX: u32 = 0x80;
    const LAYOUT_COLOR_ATTACHMENT_OPTIMAL: u32 = 2;
    const LAYOUT_SHADER_READ_ONLY_OPTIMAL: u32 = 5;
    const ACCESS_SHADER_READ: u32 = 0x20;
    const ACCESS_COLOR_ATTACHMENT_WRITE: u32 = 0x100;
    const STAGE_FRAGMENT_SHADER: u32 = 0x80;
    const STAGE_COLOR_ATTACHMENT_OUTPUT: u32 = 0x400;
    const SHADER_STAGE_VERTEX: u32 = 0x1;
    const SHADER_STAGE_FRAGMENT: u32 = 0x10;
    const DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER: u32 = 1;
    const FILTER_LINEAR: u32 = 1;
    const SAMPLER_ADDRESS_CLAMP_TO_EDGE: u32 = 2;
    const ATTACHMENT_LOAD_CLEAR: u32 = 1;
    const ATTACHMENT_STORE_STORE: u32 = 0;
    const ATTACHMENT_LOAD_DONT_CARE: u32 = 2;
    const ATTACHMENT_STORE_DONT_CARE: u32 = 1;
    const SUBPASS_EXTERNAL: u32 = u32::MAX;
    const PIPELINE_BIND_GRAPHICS: u32 = 0;
    const TOPOLOGY_TRIANGLE_LIST: u32 = 3;
    const BLEND_FACTOR_ONE: u32 = 1;
    const BLEND_FACTOR_ONE_MINUS_SRC_ALPHA: u32 = 7;
    const BLEND_OP_ADD: u32 = 0;
    const COLOR_WRITE_ALL: u32 = 0xf;
    const WHOLE_SIZE: u64 = u64::MAX;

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
    type FnFlushMappedMemoryRanges =
        extern "C" fn(Device, u32, *const MappedMemoryRange) -> VkResult;
    type FnCreateImageView =
        extern "C" fn(Device, *const ImageViewCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnDestroyHandle = extern "C" fn(Device, Handle, *const c_void);
    type FnCreateShaderModule = extern "C" fn(
        Device,
        *const ShaderModuleCreateInfo,
        *const c_void,
        *mut Handle,
    ) -> VkResult;
    type FnCreatePipelineLayout = extern "C" fn(
        Device,
        *const PipelineLayoutCreateInfo,
        *const c_void,
        *mut Handle,
    ) -> VkResult;
    type FnCreateSampler =
        extern "C" fn(Device, *const SamplerCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnCreateDescriptorSetLayout = extern "C" fn(
        Device,
        *const DescriptorSetLayoutCreateInfo,
        *const c_void,
        *mut Handle,
    ) -> VkResult;
    type FnCreateDescriptorPool = extern "C" fn(
        Device,
        *const DescriptorPoolCreateInfo,
        *const c_void,
        *mut Handle,
    ) -> VkResult;
    type FnAllocateDescriptorSets =
        extern "C" fn(Device, *const DescriptorSetAllocateInfo, *mut Handle) -> VkResult;
    type FnUpdateDescriptorSets =
        extern "C" fn(Device, u32, *const WriteDescriptorSet, u32, *const c_void);
    type FnCreateRenderPass =
        extern "C" fn(Device, *const RenderPassCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnCreateFramebuffer =
        extern "C" fn(Device, *const FramebufferCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnCreateGraphicsPipelines = extern "C" fn(
        Device,
        Handle,
        u32,
        *const GraphicsPipelineCreateInfo,
        *const c_void,
        *mut Handle,
    ) -> VkResult;
    type FnCmdCopyBufferToImage =
        extern "C" fn(CommandBuffer, Handle, Handle, u32, u32, *const BufferImageCopy);
    type FnCmdBeginRenderPass = extern "C" fn(CommandBuffer, *const RenderPassBeginInfo, u32);
    type FnCmdEndRenderPass = extern "C" fn(CommandBuffer);
    type FnCmdBindPipeline = extern "C" fn(CommandBuffer, u32, Handle);
    type FnCmdBindVertexBuffers = extern "C" fn(CommandBuffer, u32, u32, *const Handle, *const u64);
    type FnCmdBindDescriptorSets =
        extern "C" fn(CommandBuffer, u32, Handle, u32, u32, *const Handle, u32, *const u32);
    type FnCmdPushConstants = extern "C" fn(CommandBuffer, Handle, u32, u32, u32, *const c_void);
    type FnCmdDraw = extern "C" fn(CommandBuffer, u32, u32, u32, u32);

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
        flush_mapped_memory_ranges: FnFlushMappedMemoryRanges,
        invalidate_mapped_memory_ranges: FnFlushMappedMemoryRanges,
        create_image_view: FnCreateImageView,
        destroy_image_view: FnDestroyHandle,
        create_shader_module: FnCreateShaderModule,
        destroy_shader_module: FnDestroyHandle,
        create_pipeline_layout: FnCreatePipelineLayout,
        destroy_pipeline_layout: FnDestroyHandle,
        create_sampler: FnCreateSampler,
        destroy_sampler: FnDestroyHandle,
        create_descriptor_set_layout: FnCreateDescriptorSetLayout,
        destroy_descriptor_set_layout: FnDestroyHandle,
        create_descriptor_pool: FnCreateDescriptorPool,
        destroy_descriptor_pool: FnDestroyHandle,
        allocate_descriptor_sets: FnAllocateDescriptorSets,
        update_descriptor_sets: FnUpdateDescriptorSets,
        create_render_pass: FnCreateRenderPass,
        destroy_render_pass: FnDestroyHandle,
        create_framebuffer: FnCreateFramebuffer,
        destroy_framebuffer: FnDestroyHandle,
        create_graphics_pipelines: FnCreateGraphicsPipelines,
        destroy_pipeline: FnDestroyHandle,
        cmd_copy_buffer_to_image: FnCmdCopyBufferToImage,
        cmd_begin_render_pass: FnCmdBeginRenderPass,
        cmd_end_render_pass: FnCmdEndRenderPass,
        cmd_bind_pipeline: FnCmdBindPipeline,
        cmd_bind_vertex_buffers: FnCmdBindVertexBuffers,
        cmd_bind_descriptor_sets: FnCmdBindDescriptorSets,
        cmd_push_constants: FnCmdPushConstants,
        cmd_draw: FnCmdDraw,
        cmd_set_scissor: FnCmdSetScissor,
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
        create_context_ext(&[])
    }

    fn create_context_ext(extensions: &[&str]) -> Result<Context> {
        let library = Library::open()?;
        let create_instance: FnCreateInstance = library.symbol("vkCreateInstance")?;
        let get_instance_proc: FnGetInstanceProcAddr = library.symbol("vkGetInstanceProcAddr")?;

        let app_name = CString::new("CrabbyFiles").expect("static name");
        let engine_name = CString::new("Crabby Engine").expect("static name");
        let app = ApplicationInfo {
            s_type: ST_APPLICATION_INFO,
            p_next: ptr::null(),
            p_application_name: app_name.as_ptr(),
            application_version: 1,
            p_engine_name: engine_name.as_ptr(),
            engine_version: 1,
            api_version: (1 << 22), // Vulkan 1.0: everything here is core 1.0.
        };
        let ext_names: Vec<CString> = extensions
            .iter()
            .map(|e| CString::new(*e).expect("static name"))
            .collect();
        let ext_ptrs: Vec<*const c_char> = ext_names.iter().map(|e| e.as_ptr()).collect();
        let info = InstanceCreateInfo {
            s_type: ST_INSTANCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            p_application_info: &app,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: ext_ptrs.len() as u32,
            pp_enabled_extension_names: if ext_ptrs.is_empty() {
                ptr::null()
            } else {
                ext_ptrs.as_ptr()
            },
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

    /// Which destroy call a tracked handle needs.
    #[derive(Clone, Copy)]
    enum ResourceKind {
        Memory,
        Buffer,
        Image,
        ImageView,
        Sampler,
        ShaderModule,
        PipelineLayout,
        DescriptorSetLayout,
        DescriptorPool,
        RenderPass,
        Framebuffer,
        Pipeline,
        CommandPool,
        Fence,
    }

    /// Logical device plus every resource created on it. Handles are
    /// tracked in creation order and destroyed in reverse on drop,
    /// including on error paths, so callers just `track` what they make.
    struct DeviceContext {
        device: Device,
        fns: DeviceFns,
        resources: Vec<(ResourceKind, Handle)>,
    }

    impl DeviceContext {
        fn track(&mut self, kind: ResourceKind, handle: Handle) -> Handle {
            if handle != NULL_HANDLE {
                self.resources.push((kind, handle));
            }
            handle
        }

        fn allocate(
            &mut self,
            memory_props: &PhysicalDeviceMemoryProperties,
            reqs: &MemoryRequirements,
            required: u32,
            preferred: u32,
            what: &str,
        ) -> Result<Handle> {
            let type_index =
                find_memory_type(memory_props, reqs.memory_type_bits, required, preferred)
                    .ok_or_else(|| GpuError::Unsupported(format!("no memory type for {what}")))?;
            let alloc = MemoryAllocateInfo {
                s_type: ST_MEMORY_ALLOCATE_INFO,
                p_next: ptr::null(),
                allocation_size: reqs.size,
                memory_type_index: type_index,
            };
            let mut memory = NULL_HANDLE;
            check(
                "vkAllocateMemory",
                (self.fns.allocate_memory)(self.device, &alloc, ptr::null(), &mut memory),
            )?;
            Ok(self.track(ResourceKind::Memory, memory))
        }

        /// Create an image plus its backing memory. Returns both handles.
        fn create_image(
            &mut self,
            memory_props: &PhysicalDeviceMemoryProperties,
            width: u32,
            height: u32,
            format: u32,
            usage: u32,
        ) -> Result<(Handle, Handle)> {
            let info = ImageCreateInfo {
                s_type: ST_IMAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                image_type: IMAGE_TYPE_2D,
                format,
                extent: Extent3D {
                    width,
                    height,
                    depth: 1,
                },
                mip_levels: 1,
                array_layers: 1,
                samples: SAMPLE_COUNT_1,
                tiling: IMAGE_TILING_OPTIMAL,
                usage,
                sharing_mode: SHARING_MODE_EXCLUSIVE,
                queue_family_index_count: 0,
                p_queue_family_indices: ptr::null(),
                initial_layout: LAYOUT_UNDEFINED,
            };
            let mut image = NULL_HANDLE;
            check(
                "vkCreateImage",
                (self.fns.create_image)(self.device, &info, ptr::null(), &mut image),
            )?;
            self.track(ResourceKind::Image, image);
            let mut reqs = MemoryRequirements::default();
            (self.fns.get_image_memory_requirements)(self.device, image, &mut reqs);
            let memory = self.allocate(memory_props, &reqs, 0, MEMORY_DEVICE_LOCAL, "the image")?;
            check(
                "vkBindImageMemory",
                (self.fns.bind_image_memory)(self.device, image, memory, 0),
            )?;
            Ok((image, memory))
        }

        /// Create a buffer plus backing memory. `host_visible` buffers
        /// (staging, vertices, readback) prefer host-coherent memory.
        /// Returns `(buffer, memory)`.
        fn create_buffer(
            &mut self,
            memory_props: &PhysicalDeviceMemoryProperties,
            size: u64,
            usage: u32,
            host_visible: bool,
        ) -> Result<(Handle, Handle)> {
            let info = BufferCreateInfo {
                s_type: ST_BUFFER_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                size: size.max(4),
                usage,
                sharing_mode: SHARING_MODE_EXCLUSIVE,
                queue_family_index_count: 0,
                p_queue_family_indices: ptr::null(),
            };
            let mut buffer = NULL_HANDLE;
            check(
                "vkCreateBuffer",
                (self.fns.create_buffer)(self.device, &info, ptr::null(), &mut buffer),
            )?;
            self.track(ResourceKind::Buffer, buffer);
            let mut reqs = MemoryRequirements::default();
            (self.fns.get_buffer_memory_requirements)(self.device, buffer, &mut reqs);
            let (required, preferred) = if host_visible {
                (MEMORY_HOST_VISIBLE, MEMORY_HOST_COHERENT)
            } else {
                (0, MEMORY_DEVICE_LOCAL)
            };
            let memory = self.allocate(memory_props, &reqs, required, preferred, "the buffer")?;
            check(
                "vkBindBufferMemory",
                (self.fns.bind_buffer_memory)(self.device, buffer, memory, 0),
            )?;
            Ok((buffer, memory))
        }

        /// Map `memory`, copy `bytes` in, flush (for non-coherent types),
        /// unmap.
        fn write_memory(&self, memory: Handle, bytes: &[u8]) -> Result<()> {
            if bytes.is_empty() {
                return Ok(());
            }
            let mut mapped: *mut c_void = ptr::null_mut();
            check(
                "vkMapMemory",
                (self.fns.map_memory)(self.device, memory, 0, bytes.len() as u64, 0, &mut mapped),
            )?;
            unsafe {
                ptr::copy_nonoverlapping(bytes.as_ptr(), mapped as *mut u8, bytes.len());
            }
            let range = MappedMemoryRange {
                s_type: ST_MAPPED_MEMORY_RANGE,
                p_next: ptr::null(),
                memory,
                offset: 0,
                size: WHOLE_SIZE,
            };
            let flushed = check(
                "vkFlushMappedMemoryRanges",
                (self.fns.flush_mapped_memory_ranges)(self.device, 1, &range),
            );
            (self.fns.unmap_memory)(self.device, memory);
            flushed
        }

        /// Invalidate (for non-coherent types), map, copy `len` bytes out.
        fn read_memory(&self, memory: Handle, len: usize) -> Result<Vec<u8>> {
            let range = MappedMemoryRange {
                s_type: ST_MAPPED_MEMORY_RANGE,
                p_next: ptr::null(),
                memory,
                offset: 0,
                size: WHOLE_SIZE,
            };
            check(
                "vkInvalidateMappedMemoryRanges",
                (self.fns.invalidate_mapped_memory_ranges)(self.device, 1, &range),
            )?;
            let mut mapped: *mut c_void = ptr::null_mut();
            check(
                "vkMapMemory",
                (self.fns.map_memory)(self.device, memory, 0, len as u64, 0, &mut mapped),
            )?;
            let bytes = unsafe { std::slice::from_raw_parts(mapped as *const u8, len) }.to_vec();
            (self.fns.unmap_memory)(self.device, memory);
            Ok(bytes)
        }
    }

    impl Drop for DeviceContext {
        fn drop(&mut self) {
            if !self.device.is_null() {
                (self.fns.device_wait_idle)(self.device);
                for (kind, handle) in self.resources.drain(..).rev() {
                    let destroy: FnDestroyHandle = match kind {
                        ResourceKind::Memory => {
                            (self.fns.free_memory)(self.device, handle, ptr::null());
                            continue;
                        }
                        ResourceKind::Buffer => self.fns.destroy_buffer,
                        ResourceKind::Image => self.fns.destroy_image,
                        ResourceKind::ImageView => self.fns.destroy_image_view,
                        ResourceKind::Sampler => self.fns.destroy_sampler,
                        ResourceKind::ShaderModule => self.fns.destroy_shader_module,
                        ResourceKind::PipelineLayout => self.fns.destroy_pipeline_layout,
                        ResourceKind::DescriptorSetLayout => self.fns.destroy_descriptor_set_layout,
                        ResourceKind::DescriptorPool => self.fns.destroy_descriptor_pool,
                        ResourceKind::RenderPass => self.fns.destroy_render_pass,
                        ResourceKind::Framebuffer => self.fns.destroy_framebuffer,
                        ResourceKind::Pipeline => self.fns.destroy_pipeline,
                        ResourceKind::CommandPool => self.fns.destroy_command_pool,
                        ResourceKind::Fence => self.fns.destroy_fence,
                    };
                    destroy(self.device, handle, ptr::null());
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
            flush_mapped_memory_ranges: device_fn(get, device, "vkFlushMappedMemoryRanges")?,
            invalidate_mapped_memory_ranges: device_fn(
                get,
                device,
                "vkInvalidateMappedMemoryRanges",
            )?,
            create_image_view: device_fn(get, device, "vkCreateImageView")?,
            destroy_image_view: device_fn(get, device, "vkDestroyImageView")?,
            create_shader_module: device_fn(get, device, "vkCreateShaderModule")?,
            destroy_shader_module: device_fn(get, device, "vkDestroyShaderModule")?,
            create_pipeline_layout: device_fn(get, device, "vkCreatePipelineLayout")?,
            destroy_pipeline_layout: device_fn(get, device, "vkDestroyPipelineLayout")?,
            create_sampler: device_fn(get, device, "vkCreateSampler")?,
            destroy_sampler: device_fn(get, device, "vkDestroySampler")?,
            create_descriptor_set_layout: device_fn(get, device, "vkCreateDescriptorSetLayout")?,
            destroy_descriptor_set_layout: device_fn(get, device, "vkDestroyDescriptorSetLayout")?,
            create_descriptor_pool: device_fn(get, device, "vkCreateDescriptorPool")?,
            destroy_descriptor_pool: device_fn(get, device, "vkDestroyDescriptorPool")?,
            allocate_descriptor_sets: device_fn(get, device, "vkAllocateDescriptorSets")?,
            update_descriptor_sets: device_fn(get, device, "vkUpdateDescriptorSets")?,
            create_render_pass: device_fn(get, device, "vkCreateRenderPass")?,
            destroy_render_pass: device_fn(get, device, "vkDestroyRenderPass")?,
            create_framebuffer: device_fn(get, device, "vkCreateFramebuffer")?,
            destroy_framebuffer: device_fn(get, device, "vkDestroyFramebuffer")?,
            create_graphics_pipelines: device_fn(get, device, "vkCreateGraphicsPipelines")?,
            destroy_pipeline: device_fn(get, device, "vkDestroyPipeline")?,
            cmd_copy_buffer_to_image: device_fn(get, device, "vkCmdCopyBufferToImage")?,
            cmd_begin_render_pass: device_fn(get, device, "vkCmdBeginRenderPass")?,
            cmd_end_render_pass: device_fn(get, device, "vkCmdEndRenderPass")?,
            cmd_bind_pipeline: device_fn(get, device, "vkCmdBindPipeline")?,
            cmd_bind_vertex_buffers: device_fn(get, device, "vkCmdBindVertexBuffers")?,
            cmd_bind_descriptor_sets: device_fn(get, device, "vkCmdBindDescriptorSets")?,
            cmd_push_constants: device_fn(get, device, "vkCmdPushConstants")?,
            cmd_draw: device_fn(get, device, "vkCmdDraw")?,
            cmd_set_scissor: device_fn(get, device, "vkCmdSetScissor")?,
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

    /// Pick a device with the requested queue kind and create a logical
    /// device with one queue. Returns the context (kept alive by the
    /// caller), device context, queue, memory properties, device name.
    fn open_device(
        graphics: bool,
    ) -> Result<(
        Context,
        DeviceContext,
        Queue,
        PhysicalDeviceMemoryProperties,
        String,
        u32,
    )> {
        let ctx = create_context()?;
        let devices = enumerate(&ctx)?;
        let pick = |p: &Physical| {
            if graphics {
                p.info.graphics_queue_family()
            } else {
                p.info.transfer_queue_family()
            }
        };
        let physical = devices.iter().find(|p| pick(p).is_some()).ok_or_else(|| {
            GpuError::Unsupported(if graphics {
                "no Vulkan device has a graphics queue".into()
            } else {
                "no Vulkan device has a transfer queue".into()
            })
        })?;
        let queue_family = pick(physical).expect("checked above");
        let device_name = physical.info.name.clone();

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
        let fns = match load_device_fns(&ctx, device) {
            Ok(fns) => fns,
            Err(err) => {
                // No DeviceContext yet to own cleanup; destroy directly
                // through the instance proc addr if available.
                if let Ok(destroy) = instance_fn::<FnDestroyDevice>(
                    ctx.fns.get_device_proc_addr,
                    device,
                    "vkDestroyDevice",
                ) {
                    destroy(device, ptr::null());
                }
                return Err(err);
            }
        };
        let dev = DeviceContext {
            device,
            fns,
            resources: Vec::new(),
        };
        let mut queue: Queue = ptr::null_mut();
        (dev.fns.get_device_queue)(device, queue_family, 0, &mut queue);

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
        Ok((ctx, dev, queue, memory_props, device_name, queue_family))
    }

    /// Command pool + one primary command buffer, begun for one-time
    /// submit. The pool is tracked by `dev`.
    fn begin_commands(dev: &mut DeviceContext, queue_family: u32) -> Result<CommandBuffer> {
        let pool_info = CommandPoolCreateInfo {
            s_type: ST_COMMAND_POOL_CREATE_INFO,
            p_next: ptr::null(),
            flags: COMMAND_POOL_RESET,
            queue_family_index: queue_family,
        };
        let mut pool = NULL_HANDLE;
        check(
            "vkCreateCommandPool",
            (dev.fns.create_command_pool)(dev.device, &pool_info, ptr::null(), &mut pool),
        )?;
        dev.track(ResourceKind::CommandPool, pool);
        let cmd_alloc = CommandBufferAllocateInfo {
            s_type: ST_COMMAND_BUFFER_ALLOCATE_INFO,
            p_next: ptr::null(),
            command_pool: pool,
            level: COMMAND_BUFFER_LEVEL_PRIMARY,
            command_buffer_count: 1,
        };
        let mut cmd: CommandBuffer = ptr::null_mut();
        check(
            "vkAllocateCommandBuffers",
            (dev.fns.allocate_command_buffers)(dev.device, &cmd_alloc, &mut cmd),
        )?;
        let begin = CommandBufferBeginInfo {
            s_type: ST_COMMAND_BUFFER_BEGIN_INFO,
            p_next: ptr::null(),
            flags: COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT,
            p_inheritance_info: ptr::null(),
        };
        check(
            "vkBeginCommandBuffer",
            (dev.fns.begin_command_buffer)(cmd, &begin),
        )?;
        Ok(cmd)
    }

    /// End, submit, and fence-wait a command buffer.
    fn submit_and_wait(dev: &mut DeviceContext, queue: Queue, cmd: CommandBuffer) -> Result<()> {
        check("vkEndCommandBuffer", (dev.fns.end_command_buffer)(cmd))?;
        let fence_info = FenceCreateInfo {
            s_type: ST_FENCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
        };
        let mut fence = NULL_HANDLE;
        check(
            "vkCreateFence",
            (dev.fns.create_fence)(dev.device, &fence_info, ptr::null(), &mut fence),
        )?;
        dev.track(ResourceKind::Fence, fence);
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
            (dev.fns.queue_submit)(queue, 1, &submit, fence),
        )?;
        check(
            "vkWaitForFences",
            (dev.fns.wait_for_fences)(dev.device, 1, &fence, 1, u64::MAX),
        )
    }

    fn image_barrier(
        dev: &DeviceContext,
        cmd: CommandBuffer,
        image: Handle,
        old_layout: u32,
        new_layout: u32,
        src_stage: u32,
        dst_stage: u32,
        src_access: u32,
        dst_access: u32,
    ) {
        let barrier = ImageMemoryBarrier {
            s_type: ST_IMAGE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: src_access,
            dst_access_mask: dst_access,
            old_layout,
            new_layout,
            src_queue_family_index: QUEUE_FAMILY_IGNORED,
            dst_queue_family_index: QUEUE_FAMILY_IGNORED,
            image,
            subresource_range: ImageSubresourceRange {
                aspect_mask: ASPECT_COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
        };
        (dev.fns.cmd_pipeline_barrier)(
            cmd,
            src_stage,
            dst_stage,
            0,
            0,
            ptr::null(),
            0,
            ptr::null(),
            1,
            &barrier,
        );
    }

    fn copy_region(width: u32, height: u32) -> BufferImageCopy {
        BufferImageCopy {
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
        }
    }

    pub fn clear_offscreen(width: u32, height: u32, color: [f32; 4]) -> Result<ClearResult> {
        let (_ctx, mut dev, queue, memory_props, device_name, queue_family) = open_device(false)?;
        let (image, _image_memory) = dev.create_image(
            &memory_props,
            width,
            height,
            FORMAT_R8G8B8A8_UNORM,
            IMAGE_USAGE_TRANSFER_SRC | IMAGE_USAGE_TRANSFER_DST,
        )?;
        let buffer_size = u64::from(width) * u64::from(height) * 4;
        let (buffer, buffer_memory) =
            dev.create_buffer(&memory_props, buffer_size, BUFFER_USAGE_TRANSFER_DST, true)?;
        let cmd = begin_commands(&mut dev, queue_family)?;

        // UNDEFINED -> TRANSFER_DST, clear, -> TRANSFER_SRC, copy out.
        image_barrier(
            &dev,
            cmd,
            image,
            LAYOUT_UNDEFINED,
            LAYOUT_TRANSFER_DST_OPTIMAL,
            STAGE_TOP_OF_PIPE,
            STAGE_TRANSFER,
            0,
            ACCESS_TRANSFER_WRITE,
        );
        let range = ImageSubresourceRange {
            aspect_mask: ASPECT_COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        (dev.fns.cmd_clear_color_image)(cmd, image, LAYOUT_TRANSFER_DST_OPTIMAL, &color, 1, &range);
        image_barrier(
            &dev,
            cmd,
            image,
            LAYOUT_TRANSFER_DST_OPTIMAL,
            LAYOUT_TRANSFER_SRC_OPTIMAL,
            STAGE_TRANSFER,
            STAGE_TRANSFER,
            ACCESS_TRANSFER_WRITE,
            ACCESS_TRANSFER_READ,
        );
        let copy = copy_region(width, height);
        (dev.fns.cmd_copy_image_to_buffer)(
            cmd,
            image,
            LAYOUT_TRANSFER_SRC_OPTIMAL,
            buffer,
            1,
            &copy,
        );
        submit_and_wait(&mut dev, queue, cmd)?;

        let bytes = dev.read_memory(buffer_memory, buffer_size as usize)?;
        let pixels: Vec<[u8; 4]> = bytes
            .chunks_exact(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect();
        Ok(ClearResult {
            device_name,
            width,
            height,
            pixels,
        })
    }

    fn create_image_view(dev: &mut DeviceContext, image: Handle, format: u32) -> Result<Handle> {
        let info = ImageViewCreateInfo {
            s_type: ST_IMAGE_VIEW_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            image,
            view_type: IMAGE_VIEW_TYPE_2D,
            format,
            components: [0; 4], // identity swizzle
            subresource_range: ImageSubresourceRange {
                aspect_mask: ASPECT_COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
        };
        let mut view = NULL_HANDLE;
        check(
            "vkCreateImageView",
            (dev.fns.create_image_view)(dev.device, &info, ptr::null(), &mut view),
        )?;
        Ok(dev.track(ResourceKind::ImageView, view))
    }

    fn create_shader_module(dev: &mut DeviceContext, code: &[u32]) -> Result<Handle> {
        let info = ShaderModuleCreateInfo {
            s_type: ST_SHADER_MODULE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            code_size: code.len() * 4,
            p_code: code.as_ptr(),
        };
        let mut module = NULL_HANDLE;
        check(
            "vkCreateShaderModule",
            (dev.fns.create_shader_module)(dev.device, &info, ptr::null(), &mut module),
        )?;
        Ok(dev.track(ResourceKind::ShaderModule, module))
    }

    /// Record quad draws honoring batch scissors, rebinding the
    /// texture only when a run switches between atlas and image
    /// quads (mode 2). `draw_run(image_run, first_vertex, count)`
    /// binds the right descriptor set and draws.
    fn record_quad_draws(
        vertices: &[Vertex],
        batches: Option<&[QuadBatch]>,
        width: u32,
        height: u32,
        mut set_scissor: impl FnMut(Rect2D),
        mut draw_run: impl FnMut(bool, u32, u32),
    ) {
        let full = [QuadBatch {
            clip: [0, 0, width as i32, height as i32],
            start: 0,
            count: (vertices.len() / 6) as u32,
        }];
        let batches = batches.unwrap_or(&full);
        for batch in batches {
            if batch.count == 0 {
                continue;
            }
            let x0 = batch.clip[0].clamp(0, width as i32);
            let y0 = batch.clip[1].clamp(0, height as i32);
            let x1 = (batch.clip[0] + batch.clip[2]).clamp(x0, width as i32);
            let y1 = (batch.clip[1] + batch.clip[3]).clamp(y0, height as i32);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            set_scissor(Rect2D {
                offset: [x0, y0],
                extent: [(x1 - x0) as u32, (y1 - y0) as u32],
            });
            let mut start = batch.start as usize * 6;
            let end_limit = (batch.start + batch.count) as usize * 6;
            while start < end_limit {
                let image_run = (1.5..2.5).contains(&vertices[start].params[1]);
                let mut end = start + 6;
                while end < end_limit && (1.5..2.5).contains(&vertices[end].params[1]) == image_run
                {
                    end += 6;
                }
                draw_run(image_run, start as u32, (end - start) as u32);
                start = end;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_quads(
        width: u32,
        height: u32,
        clear: [f32; 4],
        quads: &[GpuQuad],
        batches: Option<&[QuadBatch]>,
        atlas: Option<&GlyphAtlas>,
        image: Option<&GpuImage>,
    ) -> Result<ClearResult> {
        let vertices = build_vertices(quads);
        let (_ctx, mut dev, queue, memory_props, device_name, queue_family) = open_device(true)?;
        let device = dev.device;

        // Color target: rendered into, then copied to the readback buffer.
        let (color_image, _color_memory) = dev.create_image(
            &memory_props,
            width,
            height,
            FORMAT_R8G8B8A8_UNORM,
            IMAGE_USAGE_COLOR_ATTACHMENT | IMAGE_USAGE_TRANSFER_SRC,
        )?;
        let color_view = create_image_view(&mut dev, color_image, FORMAT_R8G8B8A8_UNORM)?;
        let readback_size = u64::from(width) * u64::from(height) * 4;
        let (readback, readback_memory) = dev.create_buffer(
            &memory_props,
            readback_size,
            BUFFER_USAGE_TRANSFER_DST,
            true,
        )?;

        // Glyph atlas texture (a 1x1 dummy when unused, so the descriptor
        // is always valid) plus its staging buffer.
        let dummy_alpha = [0u8; 1];
        let (atlas_width, atlas_height, atlas_alpha) = match atlas {
            Some(atlas) => (atlas.width, atlas.height, atlas.alpha.as_slice()),
            None => (1, 1, dummy_alpha.as_slice()),
        };
        let (atlas_image, _atlas_memory) = dev.create_image(
            &memory_props,
            atlas_width,
            atlas_height,
            FORMAT_R8_UNORM,
            IMAGE_USAGE_SAMPLED | IMAGE_USAGE_TRANSFER_DST,
        )?;
        let atlas_view = create_image_view(&mut dev, atlas_image, FORMAT_R8_UNORM)?;
        let (atlas_staging, atlas_staging_memory) = dev.create_buffer(
            &memory_props,
            atlas_alpha.len() as u64,
            BUFFER_USAGE_TRANSFER_SRC,
            true,
        )?;
        dev.write_memory(atlas_staging_memory, atlas_alpha)?;

        // RGBA image texture for GpuQuad::Image (1x1 dummy when unused).
        let dummy_rgba = [0u8; 4];
        let (img_width, img_height, img_rgba) = match image {
            Some(image) => (image.width, image.height, image.rgba.as_slice()),
            None => (1, 1, dummy_rgba.as_slice()),
        };
        let (img_image, _img_memory) = dev.create_image(
            &memory_props,
            img_width,
            img_height,
            FORMAT_R8G8B8A8_UNORM,
            IMAGE_USAGE_SAMPLED | IMAGE_USAGE_TRANSFER_DST,
        )?;
        let img_view = create_image_view(&mut dev, img_image, FORMAT_R8G8B8A8_UNORM)?;
        let (img_staging, img_staging_memory) = dev.create_buffer(
            &memory_props,
            img_rgba.len() as u64,
            BUFFER_USAGE_TRANSFER_SRC,
            true,
        )?;
        dev.write_memory(img_staging_memory, img_rgba)?;

        let sampler_info = SamplerCreateInfo {
            s_type: ST_SAMPLER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            mag_filter: FILTER_LINEAR,
            min_filter: FILTER_LINEAR,
            mipmap_mode: 0, // nearest
            address_mode_u: SAMPLER_ADDRESS_CLAMP_TO_EDGE,
            address_mode_v: SAMPLER_ADDRESS_CLAMP_TO_EDGE,
            address_mode_w: SAMPLER_ADDRESS_CLAMP_TO_EDGE,
            mip_lod_bias: 0.0,
            anisotropy_enable: 0,
            max_anisotropy: 1.0,
            compare_enable: 0,
            compare_op: 0,
            min_lod: 0.0,
            max_lod: 0.0,
            border_color: 0,
            unnormalized_coordinates: 0,
        };
        let mut sampler = NULL_HANDLE;
        check(
            "vkCreateSampler",
            (dev.fns.create_sampler)(device, &sampler_info, ptr::null(), &mut sampler),
        )?;
        dev.track(ResourceKind::Sampler, sampler);

        // Descriptor set: one combined image sampler at set 0 binding 0.
        let binding = DescriptorSetLayoutBinding {
            binding: 0,
            descriptor_type: DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            descriptor_count: 1,
            stage_flags: SHADER_STAGE_FRAGMENT,
            p_immutable_samplers: ptr::null(),
        };
        let set_layout_info = DescriptorSetLayoutCreateInfo {
            s_type: ST_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            binding_count: 1,
            p_bindings: &binding,
        };
        let mut set_layout = NULL_HANDLE;
        check(
            "vkCreateDescriptorSetLayout",
            (dev.fns.create_descriptor_set_layout)(
                device,
                &set_layout_info,
                ptr::null(),
                &mut set_layout,
            ),
        )?;
        dev.track(ResourceKind::DescriptorSetLayout, set_layout);
        let pool_size = DescriptorPoolSize {
            descriptor_type: DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            descriptor_count: 2,
        };
        let pool_info = DescriptorPoolCreateInfo {
            s_type: ST_DESCRIPTOR_POOL_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            max_sets: 2,
            pool_size_count: 1,
            p_pool_sizes: &pool_size,
        };
        let mut descriptor_pool = NULL_HANDLE;
        check(
            "vkCreateDescriptorPool",
            (dev.fns.create_descriptor_pool)(device, &pool_info, ptr::null(), &mut descriptor_pool),
        )?;
        dev.track(ResourceKind::DescriptorPool, descriptor_pool);
        let set_layouts = [set_layout, set_layout];
        let set_alloc = DescriptorSetAllocateInfo {
            s_type: ST_DESCRIPTOR_SET_ALLOCATE_INFO,
            p_next: ptr::null(),
            descriptor_pool,
            descriptor_set_count: 2,
            p_set_layouts: set_layouts.as_ptr(),
        };
        let mut descriptor_sets = [NULL_HANDLE; 2];
        check(
            "vkAllocateDescriptorSets",
            (dev.fns.allocate_descriptor_sets)(device, &set_alloc, descriptor_sets.as_mut_ptr()),
        )?;
        let descriptor_set = descriptor_sets[0];
        let img_descriptor_set = descriptor_sets[1];
        let atlas_info = DescriptorImageInfo {
            sampler,
            image_view: atlas_view,
            image_layout: LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let img_info = DescriptorImageInfo {
            sampler,
            image_view: img_view,
            image_layout: LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let writes = [
            WriteDescriptorSet {
                s_type: ST_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: descriptor_set,
                dst_binding: 0,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &atlas_info,
                p_buffer_info: ptr::null(),
                p_texel_buffer_view: ptr::null(),
            },
            WriteDescriptorSet {
                s_type: ST_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: img_descriptor_set,
                dst_binding: 0,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &img_info,
                p_buffer_info: ptr::null(),
                p_texel_buffer_view: ptr::null(),
            },
        ];
        (dev.fns.update_descriptor_sets)(device, 2, writes.as_ptr(), 0, ptr::null());

        // Render pass: clear, draw, leave in TRANSFER_SRC for readback.
        let attachment = AttachmentDescription {
            flags: 0,
            format: FORMAT_R8G8B8A8_UNORM,
            samples: SAMPLE_COUNT_1,
            load_op: ATTACHMENT_LOAD_CLEAR,
            store_op: ATTACHMENT_STORE_STORE,
            stencil_load_op: ATTACHMENT_LOAD_DONT_CARE,
            stencil_store_op: ATTACHMENT_STORE_DONT_CARE,
            initial_layout: LAYOUT_UNDEFINED,
            final_layout: LAYOUT_TRANSFER_SRC_OPTIMAL,
        };
        let color_ref = AttachmentReference {
            attachment: 0,
            layout: LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
        };
        let subpass = SubpassDescription {
            flags: 0,
            pipeline_bind_point: PIPELINE_BIND_GRAPHICS,
            input_attachment_count: 0,
            p_input_attachments: ptr::null(),
            color_attachment_count: 1,
            p_color_attachments: &color_ref,
            p_resolve_attachments: ptr::null(),
            p_depth_stencil_attachment: ptr::null(),
            preserve_attachment_count: 0,
            p_preserve_attachments: ptr::null(),
        };
        let dependencies = [
            SubpassDependency {
                src_subpass: SUBPASS_EXTERNAL,
                dst_subpass: 0,
                src_stage_mask: STAGE_COLOR_ATTACHMENT_OUTPUT,
                dst_stage_mask: STAGE_COLOR_ATTACHMENT_OUTPUT,
                src_access_mask: 0,
                dst_access_mask: ACCESS_COLOR_ATTACHMENT_WRITE,
                dependency_flags: 0,
            },
            SubpassDependency {
                src_subpass: 0,
                dst_subpass: SUBPASS_EXTERNAL,
                src_stage_mask: STAGE_COLOR_ATTACHMENT_OUTPUT,
                dst_stage_mask: STAGE_TRANSFER,
                src_access_mask: ACCESS_COLOR_ATTACHMENT_WRITE,
                dst_access_mask: ACCESS_TRANSFER_READ,
                dependency_flags: 0,
            },
        ];
        let render_pass_info = RenderPassCreateInfo {
            s_type: ST_RENDER_PASS_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            attachment_count: 1,
            p_attachments: &attachment,
            subpass_count: 1,
            p_subpasses: &subpass,
            dependency_count: dependencies.len() as u32,
            p_dependencies: dependencies.as_ptr(),
        };
        let mut render_pass = NULL_HANDLE;
        check(
            "vkCreateRenderPass",
            (dev.fns.create_render_pass)(device, &render_pass_info, ptr::null(), &mut render_pass),
        )?;
        dev.track(ResourceKind::RenderPass, render_pass);
        let framebuffer_info = FramebufferCreateInfo {
            s_type: ST_FRAMEBUFFER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            render_pass,
            attachment_count: 1,
            p_attachments: &color_view,
            width,
            height,
            layers: 1,
        };
        let mut framebuffer = NULL_HANDLE;
        check(
            "vkCreateFramebuffer",
            (dev.fns.create_framebuffer)(device, &framebuffer_info, ptr::null(), &mut framebuffer),
        )?;
        dev.track(ResourceKind::Framebuffer, framebuffer);

        // Pipeline layout: descriptor set + viewport push constant.
        let push_range = PushConstantRange {
            stage_flags: SHADER_STAGE_VERTEX,
            offset: 0,
            size: 8,
        };
        let layout_info = PipelineLayoutCreateInfo {
            s_type: ST_PIPELINE_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            set_layout_count: 1,
            p_set_layouts: &set_layout,
            push_constant_range_count: 1,
            p_push_constant_ranges: &push_range,
        };
        let mut pipeline_layout = NULL_HANDLE;
        check(
            "vkCreatePipelineLayout",
            (dev.fns.create_pipeline_layout)(
                device,
                &layout_info,
                ptr::null(),
                &mut pipeline_layout,
            ),
        )?;
        dev.track(ResourceKind::PipelineLayout, pipeline_layout);

        let vert_module = create_shader_module(&mut dev, VERT_SPV)?;
        let frag_module = create_shader_module(&mut dev, FRAG_SPV)?;
        let main_name = CString::new("main").expect("static name");
        let stages = [
            PipelineShaderStageCreateInfo {
                s_type: ST_PIPELINE_SHADER_STAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage: SHADER_STAGE_VERTEX,
                module: vert_module,
                p_name: main_name.as_ptr(),
                p_specialization_info: ptr::null(),
            },
            PipelineShaderStageCreateInfo {
                s_type: ST_PIPELINE_SHADER_STAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage: SHADER_STAGE_FRAGMENT,
                module: frag_module,
                p_name: main_name.as_ptr(),
                p_specialization_info: ptr::null(),
            },
        ];
        let binding_desc = VertexInputBindingDescription {
            binding: 0,
            stride: std::mem::size_of::<Vertex>() as u32,
            input_rate: 0, // per-vertex
        };
        // Offsets must match `Vertex` and the shader locations.
        let attributes = [
            VertexInputAttributeDescription {
                location: 0,
                binding: 0,
                format: FORMAT_R32G32_SFLOAT,
                offset: 0,
            },
            VertexInputAttributeDescription {
                location: 1,
                binding: 0,
                format: FORMAT_R32G32_SFLOAT,
                offset: 8,
            },
            VertexInputAttributeDescription {
                location: 2,
                binding: 0,
                format: FORMAT_R32G32_SFLOAT,
                offset: 16,
            },
            VertexInputAttributeDescription {
                location: 3,
                binding: 0,
                format: FORMAT_R32G32B32A32_SFLOAT,
                offset: 24,
            },
            VertexInputAttributeDescription {
                location: 4,
                binding: 0,
                format: FORMAT_R32G32_SFLOAT,
                offset: 40,
            },
            VertexInputAttributeDescription {
                location: 5,
                binding: 0,
                format: FORMAT_R32G32_SFLOAT,
                offset: 48,
            },
        ];
        let vertex_input = PipelineVertexInputStateCreateInfo {
            s_type: ST_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            vertex_binding_description_count: 1,
            p_vertex_binding_descriptions: &binding_desc,
            vertex_attribute_description_count: attributes.len() as u32,
            p_vertex_attribute_descriptions: attributes.as_ptr(),
        };
        let input_assembly = PipelineInputAssemblyStateCreateInfo {
            s_type: ST_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            topology: TOPOLOGY_TRIANGLE_LIST,
            primitive_restart_enable: 0,
        };
        let viewport = Viewport {
            x: 0.0,
            y: 0.0,
            width: width as f32,
            height: height as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        };
        let scissor = Rect2D {
            offset: [0, 0],
            extent: [width, height],
        };
        let viewport_state = PipelineViewportStateCreateInfo {
            s_type: ST_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            viewport_count: 1,
            p_viewports: &viewport,
            scissor_count: 1,
            p_scissors: &scissor,
        };
        let rasterization = PipelineRasterizationStateCreateInfo {
            s_type: ST_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            depth_clamp_enable: 0,
            rasterizer_discard_enable: 0,
            polygon_mode: 0, // fill
            cull_mode: 0,    // none
            front_face: 0,   // counter-clockwise
            depth_bias_enable: 0,
            depth_bias_constant_factor: 0.0,
            depth_bias_clamp: 0.0,
            depth_bias_slope_factor: 0.0,
            line_width: 1.0,
        };
        let multisample = PipelineMultisampleStateCreateInfo {
            s_type: ST_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            rasterization_samples: SAMPLE_COUNT_1,
            sample_shading_enable: 0,
            min_sample_shading: 1.0,
            p_sample_mask: ptr::null(),
            alpha_to_coverage_enable: 0,
            alpha_to_one_enable: 0,
        };
        let depth_stencil = PipelineDepthStencilStateCreateInfo {
            s_type: ST_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            depth_test_enable: 0,
            depth_write_enable: 0,
            depth_compare_op: 0,
            depth_bounds_test_enable: 0,
            stencil_test_enable: 0,
            front: StencilOpState::default(),
            back: StencilOpState::default(),
            min_depth_bounds: 0.0,
            max_depth_bounds: 1.0,
        };
        // Premultiplied source-over: src ONE, dst ONE_MINUS_SRC_ALPHA.
        let blend_attachment = PipelineColorBlendAttachmentState {
            blend_enable: 1,
            src_color_blend_factor: BLEND_FACTOR_ONE,
            dst_color_blend_factor: BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
            color_blend_op: BLEND_OP_ADD,
            src_alpha_blend_factor: BLEND_FACTOR_ONE,
            dst_alpha_blend_factor: BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
            alpha_blend_op: BLEND_OP_ADD,
            color_write_mask: COLOR_WRITE_ALL,
        };
        let color_blend = PipelineColorBlendStateCreateInfo {
            s_type: ST_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            logic_op_enable: 0,
            logic_op: 0,
            attachment_count: 1,
            p_attachments: &blend_attachment,
            blend_constants: [0.0; 4],
        };
        // Scissor is dynamic so QuadBatch clips can be applied.
        let dynamic_states = [1u32]; // scissor
        let dynamic_state = PipelineDynamicStateCreateInfo {
            s_type: ST_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            dynamic_state_count: 1,
            p_dynamic_states: dynamic_states.as_ptr(),
        };
        let pipeline_info = GraphicsPipelineCreateInfo {
            s_type: ST_GRAPHICS_PIPELINE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            stage_count: stages.len() as u32,
            p_stages: stages.as_ptr(),
            p_vertex_input_state: &vertex_input,
            p_input_assembly_state: &input_assembly,
            p_tessellation_state: ptr::null(),
            p_viewport_state: &viewport_state,
            p_rasterization_state: &rasterization,
            p_multisample_state: &multisample,
            p_depth_stencil_state: &depth_stencil,
            p_color_blend_state: &color_blend,
            p_dynamic_state: &dynamic_state as *const _ as *const c_void,
            layout: pipeline_layout,
            render_pass,
            subpass: 0,
            base_pipeline_handle: NULL_HANDLE,
            base_pipeline_index: -1,
        };
        let mut pipeline = NULL_HANDLE;
        check(
            "vkCreateGraphicsPipelines",
            (dev.fns.create_graphics_pipelines)(
                device,
                NULL_HANDLE,
                1,
                &pipeline_info,
                ptr::null(),
                &mut pipeline,
            ),
        )?;
        dev.track(ResourceKind::Pipeline, pipeline);

        // Vertex buffer (host-visible; this path creates a fresh device
        // per call, so no staging copy is needed yet).
        let vertex_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(
                vertices.as_ptr() as *const u8,
                vertices.len() * std::mem::size_of::<Vertex>(),
            )
        };
        let (vertex_buffer, vertex_memory) = dev.create_buffer(
            &memory_props,
            vertex_bytes.len() as u64,
            BUFFER_USAGE_VERTEX,
            true,
        )?;
        dev.write_memory(vertex_memory, vertex_bytes)?;

        let cmd = begin_commands(&mut dev, queue_family)?;

        // Upload the atlas, then make it shader-readable.
        image_barrier(
            &dev,
            cmd,
            atlas_image,
            LAYOUT_UNDEFINED,
            LAYOUT_TRANSFER_DST_OPTIMAL,
            STAGE_TOP_OF_PIPE,
            STAGE_TRANSFER,
            0,
            ACCESS_TRANSFER_WRITE,
        );
        let atlas_copy = copy_region(atlas_width, atlas_height);
        (dev.fns.cmd_copy_buffer_to_image)(
            cmd,
            atlas_staging,
            atlas_image,
            LAYOUT_TRANSFER_DST_OPTIMAL,
            1,
            &atlas_copy,
        );
        image_barrier(
            &dev,
            cmd,
            atlas_image,
            LAYOUT_TRANSFER_DST_OPTIMAL,
            LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            STAGE_TRANSFER,
            STAGE_FRAGMENT_SHADER,
            ACCESS_TRANSFER_WRITE,
            ACCESS_SHADER_READ,
        );

        image_barrier(
            &dev,
            cmd,
            img_image,
            LAYOUT_UNDEFINED,
            LAYOUT_TRANSFER_DST_OPTIMAL,
            STAGE_TOP_OF_PIPE,
            STAGE_TRANSFER,
            0,
            ACCESS_TRANSFER_WRITE,
        );
        let img_copy = copy_region(img_width, img_height);
        (dev.fns.cmd_copy_buffer_to_image)(
            cmd,
            img_staging,
            img_image,
            LAYOUT_TRANSFER_DST_OPTIMAL,
            1,
            &img_copy,
        );
        image_barrier(
            &dev,
            cmd,
            img_image,
            LAYOUT_TRANSFER_DST_OPTIMAL,
            LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            STAGE_TRANSFER,
            STAGE_FRAGMENT_SHADER,
            ACCESS_TRANSFER_WRITE,
            ACCESS_SHADER_READ,
        );

        // The framebuffer stores premultiplied alpha (see blend state),
        // so the clear color is premultiplied on the way in and the
        // readback is un-premultiplied on the way out.
        let a = clear[3].clamp(0.0, 1.0);
        let clear_premultiplied = [
            clear[0].clamp(0.0, 1.0) * a,
            clear[1].clamp(0.0, 1.0) * a,
            clear[2].clamp(0.0, 1.0) * a,
            a,
        ];
        let begin_pass = RenderPassBeginInfo {
            s_type: ST_RENDER_PASS_BEGIN_INFO,
            p_next: ptr::null(),
            render_pass,
            framebuffer,
            render_area: scissor,
            clear_value_count: 1,
            p_clear_values: &clear_premultiplied,
        };
        (dev.fns.cmd_begin_render_pass)(cmd, &begin_pass, 0);
        (dev.fns.cmd_bind_pipeline)(cmd, PIPELINE_BIND_GRAPHICS, pipeline);
        let viewport_size = [width as f32, height as f32];
        (dev.fns.cmd_push_constants)(
            cmd,
            pipeline_layout,
            SHADER_STAGE_VERTEX,
            0,
            8,
            viewport_size.as_ptr() as *const c_void,
        );
        if !vertices.is_empty() {
            let offset: u64 = 0;
            (dev.fns.cmd_bind_vertex_buffers)(cmd, 0, 1, &vertex_buffer, &offset);
            record_quad_draws(
                &vertices,
                batches,
                width,
                height,
                |scissor| (dev.fns.cmd_set_scissor)(cmd, 0, 1, &scissor),
                |image_run, first, count| {
                    let set = if image_run {
                        img_descriptor_set
                    } else {
                        descriptor_set
                    };
                    (dev.fns.cmd_bind_descriptor_sets)(
                        cmd,
                        PIPELINE_BIND_GRAPHICS,
                        pipeline_layout,
                        0,
                        1,
                        &set,
                        0,
                        ptr::null(),
                    );
                    (dev.fns.cmd_draw)(cmd, count, 1, first, 0);
                },
            );
        }
        (dev.fns.cmd_end_render_pass)(cmd);

        // Render pass left the image in TRANSFER_SRC_OPTIMAL.
        let copy = copy_region(width, height);
        (dev.fns.cmd_copy_image_to_buffer)(
            cmd,
            color_image,
            LAYOUT_TRANSFER_SRC_OPTIMAL,
            readback,
            1,
            &copy,
        );
        submit_and_wait(&mut dev, queue, cmd)?;

        let bytes = dev.read_memory(readback_memory, readback_size as usize)?;
        let pixels: Vec<[u8; 4]> = bytes
            .chunks_exact(4)
            .map(|c| unpremultiply([c[0], c[1], c[2], c[3]]))
            .collect();
        Ok(ClearResult {
            device_name,
            width,
            height,
            pixels,
        })
    }

    fn unpremultiply(pixel: [u8; 4]) -> [u8; 4] {
        let a = u32::from(pixel[3]);
        if a == 0 {
            return [0, 0, 0, 0];
        }
        let channel = |c: u8| -> u8 { ((u32::from(c) * 255 + a / 2) / a).min(255) as u8 };
        [
            channel(pixel[0]),
            channel(pixel[1]),
            channel(pixel[2]),
            pixel[3],
        ]
    }
    // ---- Presentation: surface + swapchain -----------------------------
    //
    // Persistent presenter. One instance/device/pipeline/command pool,
    // a swapchain recreated on resize/out-of-date, two descriptor sets
    // (glyph atlas, image texture), growable host-visible vertex and
    // staging buffers, and one frame in flight (acquire semaphore,
    // render-finished semaphore, fence). Textures are re-uploaded per
    // frame from caller bytes; the image objects are reused while the
    // size/format stays the same.

    const ST_SEMAPHORE_CREATE_INFO: u32 = 9;
    const ST_PIPELINE_DYNAMIC_STATE_CREATE_INFO: u32 = 27;
    const ST_XLIB_SURFACE_CREATE_INFO: u32 = 1_000_004_000;
    const ST_WAYLAND_SURFACE_CREATE_INFO: u32 = 1_000_006_000;
    const ST_WIN32_SURFACE_CREATE_INFO: u32 = 1_000_009_000;
    const ST_SWAPCHAIN_CREATE_INFO: u32 = 1_000_001_000;
    const ST_PRESENT_INFO: u32 = 1_000_001_001;
    const FORMAT_B8G8R8A8_UNORM: u32 = 44;
    const LAYOUT_PRESENT_SRC: u32 = 1_000_001_002;
    const VK_SUBOPTIMAL: VkResult = 1_000_001_003;
    const VK_ERROR_OUT_OF_DATE: VkResult = -1_000_001_004;
    const PRESENT_MODE_MAILBOX: u32 = 1;
    const PRESENT_MODE_FIFO: u32 = 2;
    const FENCE_SIGNALED: u32 = 0x1;

    #[repr(C)]
    struct SurfaceCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        // Xlib: Display*, Window. Wayland: wl_display*, wl_surface*.
        // Win32: HINSTANCE, HWND. All are pointer-sized pairs.
        a: *mut c_void,
        b: *mut c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SurfaceCapabilities {
        min_image_count: u32,
        max_image_count: u32,
        current_extent: [u32; 2],
        min_extent: [u32; 2],
        max_extent: [u32; 2],
        max_image_array_layers: u32,
        supported_transforms: u32,
        current_transform: u32,
        supported_composite_alpha: u32,
        supported_usage_flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SurfaceFormat {
        format: u32,
        color_space: u32,
    }

    #[repr(C)]
    struct SwapchainCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        surface: Handle,
        min_image_count: u32,
        image_format: u32,
        image_color_space: u32,
        image_extent: [u32; 2],
        image_array_layers: u32,
        image_usage: u32,
        image_sharing_mode: u32,
        queue_family_index_count: u32,
        p_queue_family_indices: *const u32,
        pre_transform: u32,
        composite_alpha: u32,
        present_mode: u32,
        clipped: u32,
        old_swapchain: Handle,
    }

    #[repr(C)]
    struct PresentInfo {
        s_type: u32,
        p_next: *const c_void,
        wait_semaphore_count: u32,
        p_wait_semaphores: *const Handle,
        swapchain_count: u32,
        p_swapchains: *const Handle,
        p_image_indices: *const u32,
        p_results: *mut VkResult,
    }

    #[repr(C)]
    struct SemaphoreCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
    }

    #[repr(C)]
    struct PipelineDynamicStateCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        dynamic_state_count: u32,
        p_dynamic_states: *const u32,
    }

    type FnCreateSurface =
        extern "C" fn(Instance, *const SurfaceCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnDestroySurface = extern "C" fn(Instance, Handle, *const c_void);
    type FnGetSurfaceSupport = extern "C" fn(PhysicalDevice, u32, Handle, *mut u32) -> VkResult;
    type FnGetSurfaceCapabilities =
        extern "C" fn(PhysicalDevice, Handle, *mut SurfaceCapabilities) -> VkResult;
    type FnGetSurfaceFormats =
        extern "C" fn(PhysicalDevice, Handle, *mut u32, *mut SurfaceFormat) -> VkResult;
    type FnGetSurfacePresentModes =
        extern "C" fn(PhysicalDevice, Handle, *mut u32, *mut u32) -> VkResult;
    type FnCreateSwapchain =
        extern "C" fn(Device, *const SwapchainCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnDestroySwapchain = extern "C" fn(Device, Handle, *const c_void);
    type FnGetSwapchainImages = extern "C" fn(Device, Handle, *mut u32, *mut Handle) -> VkResult;
    type FnAcquireNextImage =
        extern "C" fn(Device, Handle, u64, Handle, Handle, *mut u32) -> VkResult;
    type FnQueuePresent = extern "C" fn(Queue, *const PresentInfo) -> VkResult;
    type FnCreateSemaphore =
        extern "C" fn(Device, *const SemaphoreCreateInfo, *const c_void, *mut Handle) -> VkResult;
    type FnDestroySemaphore = extern "C" fn(Device, Handle, *const c_void);
    type FnResetFences = extern "C" fn(Device, u32, *const Handle) -> VkResult;
    type FnResetCommandPool = extern "C" fn(Device, Handle, u32) -> VkResult;
    type FnCmdSetViewport = extern "C" fn(CommandBuffer, u32, u32, *const Viewport);
    type FnCmdSetScissor = extern "C" fn(CommandBuffer, u32, u32, *const Rect2D);

    struct SurfaceFns {
        destroy_surface: FnDestroySurface,
        get_capabilities: FnGetSurfaceCapabilities,
        get_formats: FnGetSurfaceFormats,
        get_present_modes: FnGetSurfacePresentModes,
        create_swapchain: FnCreateSwapchain,
        destroy_swapchain: FnDestroySwapchain,
        get_swapchain_images: FnGetSwapchainImages,
        acquire_next_image: FnAcquireNextImage,
        queue_present: FnQueuePresent,
        create_semaphore: FnCreateSemaphore,
        destroy_semaphore: FnDestroySemaphore,
        reset_fences: FnResetFences,
        reset_command_pool: FnResetCommandPool,
        cmd_set_viewport: FnCmdSetViewport,
        cmd_set_scissor: FnCmdSetScissor,
    }

    /// A sampled texture plus its staging buffer, reused across frames
    /// while size/format are unchanged. Destroyed manually (not via
    /// `DeviceContext::track`) because it can be recreated mid-life.
    struct Texture {
        image: Handle,
        memory: Handle,
        view: Handle,
        staging: Handle,
        staging_memory: Handle,
        staging_capacity: u64,
        width: u32,
        height: u32,
        format: u32,
    }

    impl Texture {
        fn destroy(&mut self, dev: &DeviceContext) {
            if self.view != NULL_HANDLE {
                (dev.fns.destroy_image_view)(dev.device, self.view, ptr::null());
                self.view = NULL_HANDLE;
            }
            if self.image != NULL_HANDLE {
                (dev.fns.destroy_image)(dev.device, self.image, ptr::null());
                self.image = NULL_HANDLE;
            }
            if self.staging != NULL_HANDLE {
                (dev.fns.destroy_buffer)(dev.device, self.staging, ptr::null());
                self.staging = NULL_HANDLE;
            }
            for memory in [self.memory, self.staging_memory] {
                if memory != NULL_HANDLE {
                    (dev.fns.free_memory)(dev.device, memory, ptr::null());
                }
            }
            self.memory = NULL_HANDLE;
            self.staging_memory = NULL_HANDLE;
            self.staging_capacity = 0;
        }
    }

    struct Swapchain {
        handle: Handle,
        format: u32,
        extent: (u32, u32),
        views: Vec<Handle>,
        framebuffers: Vec<Handle>,
    }

    pub struct Presenter {
        // Drop order: manual Drop destroys swapchain/surface/textures,
        // then `dev` (tracked pipeline resources + device), then `ctx`
        // (instance + loader library).
        dev: DeviceContext,
        ctx: Context,
        queue: Queue,
        memory_props: PhysicalDeviceMemoryProperties,
        device_name: String,
        physical: PhysicalDevice,
        surface: Handle,
        fns: SurfaceFns,
        swapchain: Option<Swapchain>,
        render_pass: Handle,
        pipeline: Handle,
        pipeline_layout: Handle,
        sampler: Handle,
        descriptor_sets: [Handle; 2],
        command_pool: Handle,
        cmd: CommandBuffer,
        image_available: Handle,
        render_finished: Handle,
        fence: Handle,
        vertex_buffer: Handle,
        vertex_memory: Handle,
        vertex_capacity: u64,
        atlas_tex: Option<Texture>,
        image_tex: Option<Texture>,
        recreate: bool,
        /// Content hash of each texture slot as last uploaded;
        /// unchanged textures skip the upload (and its barriers).
        tex_hash: [Option<u64>; 2],
        last_upload_bytes: u64,
    }

    impl Presenter {
        pub fn new(surface: NativeSurface, width: u32, height: u32) -> Result<Self> {
            let (ext_name, create_name, s_type, a, b) = match surface {
                NativeSurface::Xlib { display, window } => (
                    "VK_KHR_xlib_surface",
                    "vkCreateXlibSurfaceKHR",
                    ST_XLIB_SURFACE_CREATE_INFO,
                    display,
                    window as usize as *mut c_void,
                ),
                NativeSurface::Wayland { display, surface } => (
                    "VK_KHR_wayland_surface",
                    "vkCreateWaylandSurfaceKHR",
                    ST_WAYLAND_SURFACE_CREATE_INFO,
                    display,
                    surface,
                ),
                NativeSurface::Win32 { hwnd, hinstance } => (
                    "VK_KHR_win32_surface",
                    "vkCreateWin32SurfaceKHR",
                    ST_WIN32_SURFACE_CREATE_INFO,
                    hinstance,
                    hwnd,
                ),
            };
            let ctx = create_context_ext(&["VK_KHR_surface", ext_name])?;
            let get_inst = ctx.fns.get_device_proc_addr; // placeholder, replaced below
            let _ = get_inst;
            // Instance extension functions come from vkGetInstanceProcAddr,
            // which create_context_ext resolved internally; re-resolve it
            // through the loader library.
            let get_instance_proc: FnGetInstanceProcAddr =
                ctx._library.symbol("vkGetInstanceProcAddr")?;
            let create_surface: FnCreateSurface =
                instance_fn(get_instance_proc, ctx.instance, create_name)?;
            let info = SurfaceCreateInfo {
                s_type,
                p_next: ptr::null(),
                flags: 0,
                a,
                b,
            };
            let mut vk_surface = NULL_HANDLE;
            let code = create_surface(ctx.instance, &info, ptr::null(), &mut vk_surface);
            if code != VK_SUCCESS {
                return Err(GpuError::Unsupported(format!(
                    "{create_name} returned VkResult {code}"
                )));
            }
            // From here, errors must destroy the surface before returning.
            match Self::with_surface(ctx, vk_surface, get_instance_proc, width, height) {
                Ok(presenter) => Ok(presenter),
                Err(err) => Err(err),
            }
        }

        fn with_surface(
            ctx: Context,
            surface: Handle,
            get_instance_proc: FnGetInstanceProcAddr,
            width: u32,
            height: u32,
        ) -> Result<Self> {
            let destroy_surface: FnDestroySurface =
                instance_fn(get_instance_proc, ctx.instance, "vkDestroySurfaceKHR")?;
            let result = Self::build(ctx, surface, get_instance_proc, width, height);
            if result.is_err() {
                // `build` consumed ctx on success only; on error it has
                // already destroyed the surface via its guard.
            }
            let _ = destroy_surface;
            result
        }

        fn build(
            ctx: Context,
            surface: Handle,
            get_instance_proc: FnGetInstanceProcAddr,
            width: u32,
            height: u32,
        ) -> Result<Self> {
            // Guard: destroy the surface if anything below fails. On
            // success ownership moves into the Presenter (guard disarmed
            // by forgetting it after taking the handle out).
            struct SurfaceGuard {
                instance: Instance,
                surface: Handle,
                destroy: FnDestroySurface,
            }
            impl Drop for SurfaceGuard {
                fn drop(&mut self) {
                    if self.surface != NULL_HANDLE {
                        (self.destroy)(self.instance, self.surface, ptr::null());
                    }
                }
            }
            let destroy_surface: FnDestroySurface =
                instance_fn(get_instance_proc, ctx.instance, "vkDestroySurfaceKHR")?;
            let mut guard = SurfaceGuard {
                instance: ctx.instance,
                surface,
                destroy: destroy_surface,
            };

            let get_support: FnGetSurfaceSupport = instance_fn(
                get_instance_proc,
                ctx.instance,
                "vkGetPhysicalDeviceSurfaceSupportKHR",
            )?;
            let devices = enumerate(&ctx)?;
            let mut chosen: Option<(PhysicalDevice, String, u32)> = None;
            for physical in &devices {
                if let Some(family) = physical.info.graphics_queue_family() {
                    let mut supported: u32 = 0;
                    let code = get_support(physical.handle, family, surface, &mut supported);
                    if code == VK_SUCCESS && supported != 0 {
                        chosen = Some((physical.handle, physical.info.name.clone(), family));
                        break;
                    }
                }
            }
            let (physical, device_name, queue_family) = chosen.ok_or_else(|| {
                GpuError::Unsupported("no Vulkan device can present to this surface".into())
            })?;

            // Logical device with VK_KHR_swapchain.
            let priority: f32 = 1.0;
            let queue_info = DeviceQueueCreateInfo {
                s_type: ST_DEVICE_QUEUE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                queue_family_index: queue_family,
                queue_count: 1,
                p_queue_priorities: &priority,
            };
            let swapchain_ext = CString::new("VK_KHR_swapchain").expect("static name");
            let ext_ptrs = [swapchain_ext.as_ptr()];
            let device_info = DeviceCreateInfo {
                s_type: ST_DEVICE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                queue_create_info_count: 1,
                p_queue_create_infos: &queue_info,
                enabled_layer_count: 0,
                pp_enabled_layer_names: ptr::null(),
                enabled_extension_count: 1,
                pp_enabled_extension_names: ext_ptrs.as_ptr(),
                p_enabled_features: ptr::null(),
            };
            let mut device: Device = ptr::null_mut();
            check(
                "vkCreateDevice",
                (ctx.fns.create_device)(physical, &device_info, ptr::null(), &mut device),
            )?;
            let fns = load_device_fns(&ctx, device)?;
            let mut dev = DeviceContext {
                device,
                fns,
                resources: Vec::new(),
            };
            let mut queue: Queue = ptr::null_mut();
            (dev.fns.get_device_queue)(device, queue_family, 0, &mut queue);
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
            (ctx.fns.get_memory_properties)(physical, &mut memory_props);

            let get_dev = ctx.fns.get_device_proc_addr;
            let fns = SurfaceFns {
                destroy_surface,
                get_capabilities: instance_fn(
                    get_instance_proc,
                    ctx.instance,
                    "vkGetPhysicalDeviceSurfaceCapabilitiesKHR",
                )?,
                get_formats: instance_fn(
                    get_instance_proc,
                    ctx.instance,
                    "vkGetPhysicalDeviceSurfaceFormatsKHR",
                )?,
                get_present_modes: instance_fn(
                    get_instance_proc,
                    ctx.instance,
                    "vkGetPhysicalDeviceSurfacePresentModesKHR",
                )?,
                create_swapchain: device_fn(get_dev, device, "vkCreateSwapchainKHR")?,
                destroy_swapchain: device_fn(get_dev, device, "vkDestroySwapchainKHR")?,
                get_swapchain_images: device_fn(get_dev, device, "vkGetSwapchainImagesKHR")?,
                acquire_next_image: device_fn(get_dev, device, "vkAcquireNextImageKHR")?,
                queue_present: device_fn(get_dev, device, "vkQueuePresentKHR")?,
                create_semaphore: device_fn(get_dev, device, "vkCreateSemaphore")?,
                destroy_semaphore: device_fn(get_dev, device, "vkDestroySemaphore")?,
                reset_fences: device_fn(get_dev, device, "vkResetFences")?,
                reset_command_pool: device_fn(get_dev, device, "vkResetCommandPool")?,
                cmd_set_viewport: device_fn(get_dev, device, "vkCmdSetViewport")?,
                cmd_set_scissor: device_fn(get_dev, device, "vkCmdSetScissor")?,
            };

            // Sampler + descriptor sets (atlas, image), tracked by dev.
            let sampler = create_sampler(&mut dev)?;
            let (_set_layout, descriptor_sets) = create_descriptor_sets(&mut dev, sampler)?;

            // Command pool + one reusable command buffer.
            let pool_info = CommandPoolCreateInfo {
                s_type: ST_COMMAND_POOL_CREATE_INFO,
                p_next: ptr::null(),
                flags: COMMAND_POOL_RESET,
                queue_family_index: queue_family,
            };
            let mut command_pool = NULL_HANDLE;
            check(
                "vkCreateCommandPool",
                (dev.fns.create_command_pool)(device, &pool_info, ptr::null(), &mut command_pool),
            )?;
            dev.track(ResourceKind::CommandPool, command_pool);
            let cmd_alloc = CommandBufferAllocateInfo {
                s_type: ST_COMMAND_BUFFER_ALLOCATE_INFO,
                p_next: ptr::null(),
                command_pool,
                level: COMMAND_BUFFER_LEVEL_PRIMARY,
                command_buffer_count: 1,
            };
            let mut cmd: CommandBuffer = ptr::null_mut();
            check(
                "vkAllocateCommandBuffers",
                (dev.fns.allocate_command_buffers)(device, &cmd_alloc, &mut cmd),
            )?;

            // Sync objects.
            let sem_info = SemaphoreCreateInfo {
                s_type: ST_SEMAPHORE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
            };
            let mut image_available = NULL_HANDLE;
            let mut render_finished = NULL_HANDLE;
            check(
                "vkCreateSemaphore",
                (fns.create_semaphore)(device, &sem_info, ptr::null(), &mut image_available),
            )?;
            check(
                "vkCreateSemaphore",
                (fns.create_semaphore)(device, &sem_info, ptr::null(), &mut render_finished),
            )?;
            let fence_info = FenceCreateInfo {
                s_type: ST_FENCE_CREATE_INFO,
                p_next: ptr::null(),
                flags: FENCE_SIGNALED,
            };
            let mut fence = NULL_HANDLE;
            check(
                "vkCreateFence",
                (dev.fns.create_fence)(device, &fence_info, ptr::null(), &mut fence),
            )?;
            dev.track(ResourceKind::Fence, fence);

            let mut presenter = Presenter {
                dev,
                ctx,
                queue,
                memory_props,
                device_name,
                physical,
                surface: guard.surface,
                fns,
                swapchain: None,
                render_pass: NULL_HANDLE,
                pipeline: NULL_HANDLE,
                pipeline_layout: NULL_HANDLE,
                sampler,
                descriptor_sets,
                command_pool,
                cmd,
                image_available,
                render_finished,
                fence,
                vertex_buffer: NULL_HANDLE,
                vertex_memory: NULL_HANDLE,
                vertex_capacity: 0,
                atlas_tex: None,
                image_tex: None,
                recreate: true,
                tex_hash: [None, None],
                last_upload_bytes: 0,
            };
            guard.surface = NULL_HANDLE; // ownership moved
            presenter.ensure_swapchain(width, height)?;
            Ok(presenter)
        }

        pub fn device_name(&self) -> &str {
            &self.device_name
        }

        pub fn extent(&self) -> (u32, u32) {
            self.swapchain.as_ref().map(|s| s.extent).unwrap_or((0, 0))
        }

        fn destroy_swapchain(&mut self) {
            if let Some(swapchain) = self.swapchain.take() {
                (self.dev.fns.device_wait_idle)(self.dev.device);
                for framebuffer in swapchain.framebuffers {
                    (self.dev.fns.destroy_framebuffer)(self.dev.device, framebuffer, ptr::null());
                }
                for view in swapchain.views {
                    (self.dev.fns.destroy_image_view)(self.dev.device, view, ptr::null());
                }
                (self.fns.destroy_swapchain)(self.dev.device, swapchain.handle, ptr::null());
            }
        }

        fn ensure_swapchain(&mut self, width: u32, height: u32) -> Result<()> {
            if !self.recreate {
                if let Some(swapchain) = &self.swapchain {
                    if swapchain.extent == (width, height) {
                        return Ok(());
                    }
                }
            }
            let mut caps = SurfaceCapabilities::default();
            check(
                "vkGetPhysicalDeviceSurfaceCapabilitiesKHR",
                (self.fns.get_capabilities)(self.physical, self.surface, &mut caps),
            )?;
            if caps.supported_usage_flags & IMAGE_USAGE_COLOR_ATTACHMENT == 0 {
                return Err(GpuError::Unsupported(
                    "surface does not support color-attachment swapchain images".into(),
                ));
            }
            let extent = if caps.current_extent[0] != u32::MAX {
                (caps.current_extent[0], caps.current_extent[1])
            } else {
                (
                    width.clamp(caps.min_extent[0], caps.max_extent[0]),
                    height.clamp(caps.min_extent[1], caps.max_extent[1]),
                )
            };
            if extent.0 == 0 || extent.1 == 0 {
                return Err(GpuError::Unsupported(
                    "surface extent is zero (window minimized?)".into(),
                ));
            }
            // Format: prefer BGRA/RGBA UNORM, sRGB color space.
            let mut format_count: u32 = 0;
            check(
                "vkGetPhysicalDeviceSurfaceFormatsKHR",
                (self.fns.get_formats)(
                    self.physical,
                    self.surface,
                    &mut format_count,
                    ptr::null_mut(),
                ),
            )?;
            let mut formats = vec![
                SurfaceFormat {
                    format: 0,
                    color_space: 0
                };
                format_count as usize
            ];
            if format_count > 0 {
                check(
                    "vkGetPhysicalDeviceSurfaceFormatsKHR",
                    (self.fns.get_formats)(
                        self.physical,
                        self.surface,
                        &mut format_count,
                        formats.as_mut_ptr(),
                    ),
                )?;
                formats.truncate(format_count as usize);
            }
            let chosen = formats
                .iter()
                .find(|f| f.format == FORMAT_B8G8R8A8_UNORM)
                .or_else(|| formats.iter().find(|f| f.format == FORMAT_R8G8B8A8_UNORM))
                .or_else(|| formats.first())
                .copied()
                .unwrap_or(SurfaceFormat {
                    format: FORMAT_B8G8R8A8_UNORM,
                    color_space: 0,
                });
            let format = if chosen.format == 0 {
                FORMAT_B8G8R8A8_UNORM
            } else {
                chosen.format
            };
            // Present mode: MAILBOX if offered, else FIFO (guaranteed).
            let mut mode_count: u32 = 0;
            check(
                "vkGetPhysicalDeviceSurfacePresentModesKHR",
                (self.fns.get_present_modes)(
                    self.physical,
                    self.surface,
                    &mut mode_count,
                    ptr::null_mut(),
                ),
            )?;
            let mut modes = vec![0u32; mode_count as usize];
            if mode_count > 0 {
                check(
                    "vkGetPhysicalDeviceSurfacePresentModesKHR",
                    (self.fns.get_present_modes)(
                        self.physical,
                        self.surface,
                        &mut mode_count,
                        modes.as_mut_ptr(),
                    ),
                )?;
                modes.truncate(mode_count as usize);
            }
            let present_mode = if modes.contains(&PRESENT_MODE_MAILBOX) {
                PRESENT_MODE_MAILBOX
            } else {
                PRESENT_MODE_FIFO
            };
            let mut image_count = caps.min_image_count + 1;
            if caps.max_image_count > 0 {
                image_count = image_count.min(caps.max_image_count);
            }
            let composite_alpha = if caps.supported_composite_alpha & 0x1 != 0 {
                0x1 // opaque
            } else {
                caps.supported_composite_alpha & caps.supported_composite_alpha.wrapping_neg()
            };

            self.destroy_swapchain();
            let info = SwapchainCreateInfo {
                s_type: ST_SWAPCHAIN_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                surface: self.surface,
                min_image_count: image_count,
                image_format: format,
                image_color_space: chosen.color_space,
                image_extent: [extent.0, extent.1],
                image_array_layers: 1,
                image_usage: IMAGE_USAGE_COLOR_ATTACHMENT,
                image_sharing_mode: SHARING_MODE_EXCLUSIVE,
                queue_family_index_count: 0,
                p_queue_family_indices: ptr::null(),
                pre_transform: caps.current_transform,
                composite_alpha,
                present_mode,
                clipped: 1,
                old_swapchain: NULL_HANDLE,
            };
            let mut handle = NULL_HANDLE;
            check(
                "vkCreateSwapchainKHR",
                (self.fns.create_swapchain)(self.dev.device, &info, ptr::null(), &mut handle),
            )?;
            let mut count: u32 = 0;
            check(
                "vkGetSwapchainImagesKHR",
                (self.fns.get_swapchain_images)(
                    self.dev.device,
                    handle,
                    &mut count,
                    ptr::null_mut(),
                ),
            )?;
            let mut images = vec![NULL_HANDLE; count as usize];
            check(
                "vkGetSwapchainImagesKHR",
                (self.fns.get_swapchain_images)(
                    self.dev.device,
                    handle,
                    &mut count,
                    images.as_mut_ptr(),
                ),
            )?;
            images.truncate(count as usize);

            // Render pass + pipeline are format-specific; rebuild when
            // the format changes (first creation included).
            let need_pipeline = self.render_pass == NULL_HANDLE
                || self
                    .swapchain
                    .as_ref()
                    .map(|s| s.format != format)
                    .unwrap_or(true);
            if need_pipeline {
                self.create_pipeline(format)?;
            }
            let mut views = Vec::new();
            let mut framebuffers = Vec::new();
            for image in &images {
                // Views/framebuffers are destroyed with the swapchain,
                // so they are not tracked by DeviceContext.
                let view_info = ImageViewCreateInfo {
                    s_type: ST_IMAGE_VIEW_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    image: *image,
                    view_type: IMAGE_VIEW_TYPE_2D,
                    format,
                    components: [0; 4],
                    subresource_range: ImageSubresourceRange {
                        aspect_mask: ASPECT_COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                };
                let mut view = NULL_HANDLE;
                check(
                    "vkCreateImageView",
                    (self.dev.fns.create_image_view)(
                        self.dev.device,
                        &view_info,
                        ptr::null(),
                        &mut view,
                    ),
                )?;
                views.push(view);
                let fb_info = FramebufferCreateInfo {
                    s_type: ST_FRAMEBUFFER_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    render_pass: self.render_pass,
                    attachment_count: 1,
                    p_attachments: &view,
                    width: extent.0,
                    height: extent.1,
                    layers: 1,
                };
                let mut framebuffer = NULL_HANDLE;
                check(
                    "vkCreateFramebuffer",
                    (self.dev.fns.create_framebuffer)(
                        self.dev.device,
                        &fb_info,
                        ptr::null(),
                        &mut framebuffer,
                    ),
                )?;
                framebuffers.push(framebuffer);
            }
            self.swapchain = Some(Swapchain {
                handle,
                format,
                extent,
                views,
                framebuffers,
            });
            self.recreate = false;
            Ok(())
        }

        fn create_pipeline(&mut self, format: u32) -> Result<()> {
            // Old pipeline/render pass stay tracked and are destroyed
            // with the device; format changes are rare (never in
            // practice on one display).
            let attachment = AttachmentDescription {
                flags: 0,
                format,
                samples: SAMPLE_COUNT_1,
                load_op: ATTACHMENT_LOAD_CLEAR,
                store_op: ATTACHMENT_STORE_STORE,
                stencil_load_op: ATTACHMENT_LOAD_DONT_CARE,
                stencil_store_op: ATTACHMENT_STORE_DONT_CARE,
                initial_layout: LAYOUT_UNDEFINED,
                final_layout: LAYOUT_PRESENT_SRC,
            };
            let color_ref = AttachmentReference {
                attachment: 0,
                layout: LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            };
            let subpass = SubpassDescription {
                flags: 0,
                pipeline_bind_point: PIPELINE_BIND_GRAPHICS,
                input_attachment_count: 0,
                p_input_attachments: ptr::null(),
                color_attachment_count: 1,
                p_color_attachments: &color_ref,
                p_resolve_attachments: ptr::null(),
                p_depth_stencil_attachment: ptr::null(),
                preserve_attachment_count: 0,
                p_preserve_attachments: ptr::null(),
            };
            let dependencies = [
                SubpassDependency {
                    src_subpass: SUBPASS_EXTERNAL,
                    dst_subpass: 0,
                    src_stage_mask: STAGE_COLOR_ATTACHMENT_OUTPUT,
                    dst_stage_mask: STAGE_COLOR_ATTACHMENT_OUTPUT,
                    src_access_mask: 0,
                    dst_access_mask: ACCESS_COLOR_ATTACHMENT_WRITE,
                    dependency_flags: 0,
                },
                SubpassDependency {
                    src_subpass: 0,
                    dst_subpass: SUBPASS_EXTERNAL,
                    src_stage_mask: STAGE_COLOR_ATTACHMENT_OUTPUT,
                    dst_stage_mask: STAGE_TOP_OF_PIPE,
                    src_access_mask: ACCESS_COLOR_ATTACHMENT_WRITE,
                    dst_access_mask: 0,
                    dependency_flags: 0,
                },
            ];
            let render_pass_info = RenderPassCreateInfo {
                s_type: ST_RENDER_PASS_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                attachment_count: 1,
                p_attachments: &attachment,
                subpass_count: 1,
                p_subpasses: &subpass,
                dependency_count: dependencies.len() as u32,
                p_dependencies: dependencies.as_ptr(),
            };
            let mut render_pass = NULL_HANDLE;
            check(
                "vkCreateRenderPass",
                (self.dev.fns.create_render_pass)(
                    self.dev.device,
                    &render_pass_info,
                    ptr::null(),
                    &mut render_pass,
                ),
            )?;
            self.dev.track(ResourceKind::RenderPass, render_pass);
            self.render_pass = render_pass;

            let (layout, pipeline) = create_quad_pipeline(&mut self.dev, render_pass, true)?;
            self.pipeline_layout = layout;
            self.pipeline = pipeline;
            Ok(())
        }

        pub fn last_upload_bytes(&self) -> u64 {
            self.last_upload_bytes
        }

        /// Ensure `slot` holds a texture of the given shape and stage
        /// `bytes` for upload in the next command buffer. Returns
        /// whether an upload must be recorded: false when the texture
        /// already holds exactly these bytes (hash match), which is
        /// the common case for the glyph atlas across frames.
        fn prepare_texture(
            &mut self,
            slot: usize,
            width: u32,
            height: u32,
            format: u32,
            bytes: &[u8],
        ) -> Result<bool> {
            // FNV-1a over shape + bytes, 8 bytes at a time.
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            let mut mix = |value: u64| {
                hash ^= value;
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            };
            mix(u64::from(width) | (u64::from(height) << 32));
            mix(u64::from(format) | ((bytes.len() as u64) << 32));
            let mut chunks = bytes.chunks_exact(8);
            for chunk in &mut chunks {
                mix(u64::from_le_bytes(chunk.try_into().expect("8 bytes")));
            }
            for &byte in chunks.remainder() {
                mix(u64::from(byte));
            }
            let shape_matches = {
                let current = if slot == 0 {
                    &self.atlas_tex
                } else {
                    &self.image_tex
                };
                current
                    .as_ref()
                    .map(|t| t.width == width && t.height == height && t.format == format)
                    .unwrap_or(false)
            };
            if shape_matches && self.tex_hash[slot] == Some(hash) {
                return Ok(false);
            }
            self.tex_hash[slot] = Some(hash);
            let current = if slot == 0 {
                &mut self.atlas_tex
            } else {
                &mut self.image_tex
            };
            let fits = current
                .as_ref()
                .map(|t| t.width == width && t.height == height && t.format == format)
                .unwrap_or(false);
            if !fits {
                if let Some(mut old) = current.take() {
                    (self.dev.fns.device_wait_idle)(self.dev.device);
                    old.destroy(&self.dev);
                }
                // Untracked image/memory/view/staging: destroyed by
                // Texture::destroy on recreate/drop. create_image and
                // create_buffer track their handles, so build manually
                // here instead.
                let texture = create_texture(
                    &mut self.dev,
                    &self.memory_props,
                    width,
                    height,
                    format,
                    bytes.len() as u64,
                )?;
                *current = Some(texture);
            }
            let texture = current.as_mut().expect("just ensured");
            if (bytes.len() as u64) > texture.staging_capacity {
                (self.dev.fns.device_wait_idle)(self.dev.device);
                let (staging, staging_memory) = create_buffer_untracked(
                    &mut self.dev,
                    &self.memory_props,
                    bytes.len() as u64,
                    BUFFER_USAGE_TRANSFER_SRC,
                    true,
                )?;
                (self.dev.fns.destroy_buffer)(self.dev.device, texture.staging, ptr::null());
                (self.dev.fns.free_memory)(self.dev.device, texture.staging_memory, ptr::null());
                texture.staging = staging;
                texture.staging_memory = staging_memory;
                texture.staging_capacity = bytes.len() as u64;
            }
            self.dev.write_memory(texture.staging_memory, bytes)?;
            // Point the descriptor set at this texture.
            let image_info = DescriptorImageInfo {
                sampler: self.sampler,
                image_view: texture.view,
                image_layout: LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            };
            let write = WriteDescriptorSet {
                s_type: ST_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: self.descriptor_sets[slot],
                dst_binding: 0,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &image_info,
                p_buffer_info: ptr::null(),
                p_texel_buffer_view: ptr::null(),
            };
            (self.dev.fns.update_descriptor_sets)(self.dev.device, 1, &write, 0, ptr::null());
            Ok(true)
        }

        fn record_upload(&self, cmd: CommandBuffer, slot: usize) {
            let texture = if slot == 0 {
                self.atlas_tex.as_ref()
            } else {
                self.image_tex.as_ref()
            }
            .expect("prepared");
            image_barrier(
                &self.dev,
                cmd,
                texture.image,
                LAYOUT_UNDEFINED,
                LAYOUT_TRANSFER_DST_OPTIMAL,
                STAGE_TOP_OF_PIPE,
                STAGE_TRANSFER,
                0,
                ACCESS_TRANSFER_WRITE,
            );
            let copy = copy_region(texture.width, texture.height);
            (self.dev.fns.cmd_copy_buffer_to_image)(
                cmd,
                texture.staging,
                texture.image,
                LAYOUT_TRANSFER_DST_OPTIMAL,
                1,
                &copy,
            );
            image_barrier(
                &self.dev,
                cmd,
                texture.image,
                LAYOUT_TRANSFER_DST_OPTIMAL,
                LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                STAGE_TRANSFER,
                STAGE_FRAGMENT_SHADER,
                ACCESS_TRANSFER_WRITE,
                ACCESS_SHADER_READ,
            );
        }

        #[allow(clippy::too_many_arguments)]
        pub fn present_quads(
            &mut self,
            width: u32,
            height: u32,
            clear: [f32; 4],
            quads: &[GpuQuad],
            batches: Option<&[QuadBatch]>,
            atlas: Option<&GlyphAtlas>,
            image: Option<&GpuImage>,
        ) -> Result<()> {
            let dummy_alpha = [0u8; 1];
            let (aw, ah, ab) = match atlas {
                Some(atlas) => (atlas.width, atlas.height, atlas.alpha.as_slice()),
                None => (1, 1, dummy_alpha.as_slice()),
            };
            let dummy_rgba = [0u8; 4];
            let (iw, ih, ib) = match image {
                Some(image) => (image.width, image.height, image.rgba.as_slice()),
                None => (1, 1, dummy_rgba.as_slice()),
            };
            let result = self.present_internal(
                width,
                height,
                clear,
                quads,
                batches,
                (aw, ah, FORMAT_R8_UNORM, ab),
                (iw, ih, FORMAT_R8G8B8A8_UNORM, ib),
            );
            if result.is_err() {
                // An upload may not have executed; force re-upload.
                self.tex_hash = [None, None];
            }
            result
        }

        pub fn present_framebuffer(
            &mut self,
            pixels: &[u32],
            width: u32,
            height: u32,
        ) -> Result<()> {
            // ARGB8888 u32 in little-endian memory is B,G,R,A bytes:
            // upload as B8G8R8A8 and sampling yields correct RGBA.
            let bytes: &[u8] = unsafe {
                std::slice::from_raw_parts(pixels.as_ptr() as *const u8, pixels.len() * 4)
            };
            let quad = [GpuQuad::Image {
                rect: [0.0, 0.0, width as f32, height as f32],
                uv: [0.0, 0.0, 1.0, 1.0],
                color: [1.0, 1.0, 1.0, 1.0],
            }];
            let dummy_alpha = [0u8; 1];
            let result = self.present_internal(
                width,
                height,
                [0.0, 0.0, 0.0, 1.0],
                &quad,
                None,
                (1, 1, FORMAT_R8_UNORM, &dummy_alpha),
                (width, height, FORMAT_B8G8R8A8_UNORM, bytes),
            );
            if result.is_err() {
                self.tex_hash = [None, None];
            }
            result
        }

        #[allow(clippy::too_many_arguments)]
        fn present_internal(
            &mut self,
            width: u32,
            height: u32,
            clear: [f32; 4],
            quads: &[GpuQuad],
            batches: Option<&[QuadBatch]>,
            atlas: (u32, u32, u32, &[u8]),
            image: (u32, u32, u32, &[u8]),
        ) -> Result<()> {
            self.ensure_swapchain(width, height)?;
            let vertices = build_vertices(quads);

            // Acquire (recreate once on out-of-date).
            let mut image_index: u32 = 0;
            let swapchain_handle = self.swapchain.as_ref().expect("ensured").handle;
            let mut code = (self.fns.acquire_next_image)(
                self.dev.device,
                swapchain_handle,
                u64::MAX,
                self.image_available,
                NULL_HANDLE,
                &mut image_index,
            );
            if code == VK_ERROR_OUT_OF_DATE {
                self.recreate = true;
                self.ensure_swapchain(width, height)?;
                let handle = self.swapchain.as_ref().expect("ensured").handle;
                code = (self.fns.acquire_next_image)(
                    self.dev.device,
                    handle,
                    u64::MAX,
                    self.image_available,
                    NULL_HANDLE,
                    &mut image_index,
                );
            }
            if code == VK_SUBOPTIMAL {
                self.recreate = true;
            } else {
                check("vkAcquireNextImageKHR", code)?;
            }
            let extent = self.swapchain.as_ref().expect("ensured").extent;
            let framebuffer =
                self.swapchain.as_ref().expect("ensured").framebuffers[image_index as usize];

            // One frame in flight: wait for the previous submit.
            check(
                "vkWaitForFences",
                (self.dev.fns.wait_for_fences)(self.dev.device, 1, &self.fence, 1, u64::MAX),
            )?;
            check(
                "vkResetFences",
                (self.fns.reset_fences)(self.dev.device, 1, &self.fence),
            )?;

            let upload_atlas = self.prepare_texture(0, atlas.0, atlas.1, atlas.2, atlas.3)?;
            let upload_image = self.prepare_texture(1, image.0, image.1, image.2, image.3)?;
            self.last_upload_bytes = (if upload_atlas { atlas.3.len() } else { 0 }
                + if upload_image { image.3.len() } else { 0 })
                as u64;

            // Vertex buffer (growable, host-visible).
            let vertex_bytes: &[u8] = unsafe {
                std::slice::from_raw_parts(
                    vertices.as_ptr() as *const u8,
                    vertices.len() * std::mem::size_of::<Vertex>(),
                )
            };
            if (vertex_bytes.len() as u64) > self.vertex_capacity {
                let (buffer, memory) = create_buffer_untracked(
                    &mut self.dev,
                    &self.memory_props,
                    vertex_bytes.len() as u64,
                    BUFFER_USAGE_VERTEX,
                    true,
                )?;
                if self.vertex_buffer != NULL_HANDLE {
                    (self.dev.fns.destroy_buffer)(self.dev.device, self.vertex_buffer, ptr::null());
                    (self.dev.fns.free_memory)(self.dev.device, self.vertex_memory, ptr::null());
                }
                self.vertex_buffer = buffer;
                self.vertex_memory = memory;
                self.vertex_capacity = vertex_bytes.len() as u64;
            }
            if !vertex_bytes.is_empty() {
                self.dev.write_memory(self.vertex_memory, vertex_bytes)?;
            }

            check(
                "vkResetCommandPool",
                (self.fns.reset_command_pool)(self.dev.device, self.command_pool, 0),
            )?;
            let begin = CommandBufferBeginInfo {
                s_type: ST_COMMAND_BUFFER_BEGIN_INFO,
                p_next: ptr::null(),
                flags: COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT,
                p_inheritance_info: ptr::null(),
            };
            check(
                "vkBeginCommandBuffer",
                (self.dev.fns.begin_command_buffer)(self.cmd, &begin),
            )?;
            if upload_atlas {
                self.record_upload(self.cmd, 0);
            }
            if upload_image {
                self.record_upload(self.cmd, 1);
            }

            let a = clear[3].clamp(0.0, 1.0);
            let clear_premultiplied = [
                clear[0].clamp(0.0, 1.0) * a,
                clear[1].clamp(0.0, 1.0) * a,
                clear[2].clamp(0.0, 1.0) * a,
                a,
            ];
            let scissor = Rect2D {
                offset: [0, 0],
                extent: [extent.0, extent.1],
            };
            let begin_pass = RenderPassBeginInfo {
                s_type: ST_RENDER_PASS_BEGIN_INFO,
                p_next: ptr::null(),
                render_pass: self.render_pass,
                framebuffer,
                render_area: scissor,
                clear_value_count: 1,
                p_clear_values: &clear_premultiplied,
            };
            (self.dev.fns.cmd_begin_render_pass)(self.cmd, &begin_pass, 0);
            (self.dev.fns.cmd_bind_pipeline)(self.cmd, PIPELINE_BIND_GRAPHICS, self.pipeline);
            let viewport = Viewport {
                x: 0.0,
                y: 0.0,
                width: extent.0 as f32,
                height: extent.1 as f32,
                min_depth: 0.0,
                max_depth: 1.0,
            };
            (self.fns.cmd_set_viewport)(self.cmd, 0, 1, &viewport);
            (self.fns.cmd_set_scissor)(self.cmd, 0, 1, &scissor);
            // Quads are laid out for the requested window size; scale
            // to the actual swapchain extent via the push constant
            // (identical unless the surface clamped the size).
            let viewport_size = [width as f32, height as f32];
            (self.dev.fns.cmd_push_constants)(
                self.cmd,
                self.pipeline_layout,
                SHADER_STAGE_VERTEX,
                0,
                8,
                viewport_size.as_ptr() as *const c_void,
            );
            if !vertices.is_empty() {
                let offset: u64 = 0;
                (self.dev.fns.cmd_bind_vertex_buffers)(
                    self.cmd,
                    0,
                    1,
                    &self.vertex_buffer,
                    &offset,
                );
                // Borrow split: closures need dev/cmd/sets while
                // record_quad_draws walks the batches.
                let dev_fns = &self.dev.fns;
                let cmd = self.cmd;
                let layout = self.pipeline_layout;
                let sets = self.descriptor_sets;
                record_quad_draws(
                    &vertices,
                    batches,
                    extent.0,
                    extent.1,
                    |scissor| (self.fns.cmd_set_scissor)(cmd, 0, 1, &scissor),
                    |image_run, first, count| {
                        let set = sets[if image_run { 1 } else { 0 }];
                        (dev_fns.cmd_bind_descriptor_sets)(
                            cmd,
                            PIPELINE_BIND_GRAPHICS,
                            layout,
                            0,
                            1,
                            &set,
                            0,
                            ptr::null(),
                        );
                        (dev_fns.cmd_draw)(cmd, count, 1, first, 0);
                    },
                );
            }
            (self.dev.fns.cmd_end_render_pass)(self.cmd);
            check(
                "vkEndCommandBuffer",
                (self.dev.fns.end_command_buffer)(self.cmd),
            )?;

            let wait_stage = STAGE_COLOR_ATTACHMENT_OUTPUT;
            let submit = SubmitInfo {
                s_type: ST_SUBMIT_INFO,
                p_next: ptr::null(),
                wait_semaphore_count: 1,
                p_wait_semaphores: &self.image_available,
                p_wait_dst_stage_mask: &wait_stage,
                command_buffer_count: 1,
                p_command_buffers: &self.cmd,
                signal_semaphore_count: 1,
                p_signal_semaphores: &self.render_finished,
            };
            check(
                "vkQueueSubmit",
                (self.dev.fns.queue_submit)(self.queue, 1, &submit, self.fence),
            )?;
            let swapchain_handle = self.swapchain.as_ref().expect("ensured").handle;
            let present = PresentInfo {
                s_type: ST_PRESENT_INFO,
                p_next: ptr::null(),
                wait_semaphore_count: 1,
                p_wait_semaphores: &self.render_finished,
                swapchain_count: 1,
                p_swapchains: &swapchain_handle,
                p_image_indices: &image_index,
                p_results: ptr::null_mut(),
            };
            let code = (self.fns.queue_present)(self.queue, &present);
            if code == VK_ERROR_OUT_OF_DATE || code == VK_SUBOPTIMAL {
                self.recreate = true;
                Ok(())
            } else {
                check("vkQueuePresentKHR", code)
            }
        }
    }

    impl Drop for Presenter {
        fn drop(&mut self) {
            (self.dev.fns.device_wait_idle)(self.dev.device);
            self.destroy_swapchain();
            if let Some(mut texture) = self.atlas_tex.take() {
                texture.destroy(&self.dev);
            }
            if let Some(mut texture) = self.image_tex.take() {
                texture.destroy(&self.dev);
            }
            if self.vertex_buffer != NULL_HANDLE {
                (self.dev.fns.destroy_buffer)(self.dev.device, self.vertex_buffer, ptr::null());
                (self.dev.fns.free_memory)(self.dev.device, self.vertex_memory, ptr::null());
            }
            for semaphore in [self.image_available, self.render_finished] {
                if semaphore != NULL_HANDLE {
                    (self.fns.destroy_semaphore)(self.dev.device, semaphore, ptr::null());
                }
            }
            if self.surface != NULL_HANDLE {
                (self.fns.destroy_surface)(self.ctx.instance, self.surface, ptr::null());
                self.surface = NULL_HANDLE;
            }
            // dev (tracked pipeline/descriptors/pool/fence + device)
            // and ctx (instance + library) drop after this.
        }
    }

    fn create_sampler(dev: &mut DeviceContext) -> Result<Handle> {
        let info = SamplerCreateInfo {
            s_type: ST_SAMPLER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            mag_filter: FILTER_LINEAR,
            min_filter: FILTER_LINEAR,
            mipmap_mode: 0,
            address_mode_u: SAMPLER_ADDRESS_CLAMP_TO_EDGE,
            address_mode_v: SAMPLER_ADDRESS_CLAMP_TO_EDGE,
            address_mode_w: SAMPLER_ADDRESS_CLAMP_TO_EDGE,
            mip_lod_bias: 0.0,
            anisotropy_enable: 0,
            max_anisotropy: 1.0,
            compare_enable: 0,
            compare_op: 0,
            min_lod: 0.0,
            max_lod: 0.0,
            border_color: 0,
            unnormalized_coordinates: 0,
        };
        let mut sampler = NULL_HANDLE;
        check(
            "vkCreateSampler",
            (dev.fns.create_sampler)(dev.device, &info, ptr::null(), &mut sampler),
        )?;
        Ok(dev.track(ResourceKind::Sampler, sampler))
    }

    fn create_descriptor_sets(
        dev: &mut DeviceContext,
        _sampler: Handle,
    ) -> Result<(Handle, [Handle; 2])> {
        let binding = DescriptorSetLayoutBinding {
            binding: 0,
            descriptor_type: DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            descriptor_count: 1,
            stage_flags: SHADER_STAGE_FRAGMENT,
            p_immutable_samplers: ptr::null(),
        };
        let set_layout_info = DescriptorSetLayoutCreateInfo {
            s_type: ST_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            binding_count: 1,
            p_bindings: &binding,
        };
        let mut set_layout = NULL_HANDLE;
        check(
            "vkCreateDescriptorSetLayout",
            (dev.fns.create_descriptor_set_layout)(
                dev.device,
                &set_layout_info,
                ptr::null(),
                &mut set_layout,
            ),
        )?;
        dev.track(ResourceKind::DescriptorSetLayout, set_layout);
        let pool_size = DescriptorPoolSize {
            descriptor_type: DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            descriptor_count: 2,
        };
        let pool_info = DescriptorPoolCreateInfo {
            s_type: ST_DESCRIPTOR_POOL_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            max_sets: 2,
            pool_size_count: 1,
            p_pool_sizes: &pool_size,
        };
        let mut descriptor_pool = NULL_HANDLE;
        check(
            "vkCreateDescriptorPool",
            (dev.fns.create_descriptor_pool)(
                dev.device,
                &pool_info,
                ptr::null(),
                &mut descriptor_pool,
            ),
        )?;
        dev.track(ResourceKind::DescriptorPool, descriptor_pool);
        let set_layouts = [set_layout, set_layout];
        let set_alloc = DescriptorSetAllocateInfo {
            s_type: ST_DESCRIPTOR_SET_ALLOCATE_INFO,
            p_next: ptr::null(),
            descriptor_pool,
            descriptor_set_count: 2,
            p_set_layouts: set_layouts.as_ptr(),
        };
        let mut sets = [NULL_HANDLE; 2];
        check(
            "vkAllocateDescriptorSets",
            (dev.fns.allocate_descriptor_sets)(dev.device, &set_alloc, sets.as_mut_ptr()),
        )?;
        Ok((set_layout, sets))
    }

    /// Quad pipeline for presentation: dynamic viewport/scissor so one
    /// pipeline serves every swapchain extent. Layout + pipeline are
    /// tracked by `dev`.
    fn create_quad_pipeline(
        dev: &mut DeviceContext,
        render_pass: Handle,
        dynamic_viewport: bool,
    ) -> Result<(Handle, Handle)> {
        // Descriptor set layout must match create_descriptor_sets; the
        // presenter creates its own here and the sets were allocated
        // from an identical layout (Vulkan allows compatible layouts).
        let binding = DescriptorSetLayoutBinding {
            binding: 0,
            descriptor_type: DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            descriptor_count: 1,
            stage_flags: SHADER_STAGE_FRAGMENT,
            p_immutable_samplers: ptr::null(),
        };
        let set_layout_info = DescriptorSetLayoutCreateInfo {
            s_type: ST_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            binding_count: 1,
            p_bindings: &binding,
        };
        let mut set_layout = NULL_HANDLE;
        check(
            "vkCreateDescriptorSetLayout",
            (dev.fns.create_descriptor_set_layout)(
                dev.device,
                &set_layout_info,
                ptr::null(),
                &mut set_layout,
            ),
        )?;
        dev.track(ResourceKind::DescriptorSetLayout, set_layout);
        let push_range = PushConstantRange {
            stage_flags: SHADER_STAGE_VERTEX,
            offset: 0,
            size: 8,
        };
        let layout_info = PipelineLayoutCreateInfo {
            s_type: ST_PIPELINE_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            set_layout_count: 1,
            p_set_layouts: &set_layout,
            push_constant_range_count: 1,
            p_push_constant_ranges: &push_range,
        };
        let mut pipeline_layout = NULL_HANDLE;
        check(
            "vkCreatePipelineLayout",
            (dev.fns.create_pipeline_layout)(
                dev.device,
                &layout_info,
                ptr::null(),
                &mut pipeline_layout,
            ),
        )?;
        dev.track(ResourceKind::PipelineLayout, pipeline_layout);

        let vert_module = create_shader_module(dev, VERT_SPV)?;
        let frag_module = create_shader_module(dev, FRAG_SPV)?;
        let main_name = CString::new("main").expect("static name");
        let stages = [
            PipelineShaderStageCreateInfo {
                s_type: ST_PIPELINE_SHADER_STAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage: SHADER_STAGE_VERTEX,
                module: vert_module,
                p_name: main_name.as_ptr(),
                p_specialization_info: ptr::null(),
            },
            PipelineShaderStageCreateInfo {
                s_type: ST_PIPELINE_SHADER_STAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage: SHADER_STAGE_FRAGMENT,
                module: frag_module,
                p_name: main_name.as_ptr(),
                p_specialization_info: ptr::null(),
            },
        ];
        let binding_desc = VertexInputBindingDescription {
            binding: 0,
            stride: std::mem::size_of::<Vertex>() as u32,
            input_rate: 0,
        };
        let attributes = [
            (0u32, FORMAT_R32G32_SFLOAT, 0u32),
            (1, FORMAT_R32G32_SFLOAT, 8),
            (2, FORMAT_R32G32_SFLOAT, 16),
            (3, FORMAT_R32G32B32A32_SFLOAT, 24),
            (4, FORMAT_R32G32_SFLOAT, 40),
            (5, FORMAT_R32G32_SFLOAT, 48),
        ]
        .map(
            |(location, format, offset)| VertexInputAttributeDescription {
                location,
                binding: 0,
                format,
                offset,
            },
        );
        let vertex_input = PipelineVertexInputStateCreateInfo {
            s_type: ST_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            vertex_binding_description_count: 1,
            p_vertex_binding_descriptions: &binding_desc,
            vertex_attribute_description_count: attributes.len() as u32,
            p_vertex_attribute_descriptions: attributes.as_ptr(),
        };
        let input_assembly = PipelineInputAssemblyStateCreateInfo {
            s_type: ST_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            topology: TOPOLOGY_TRIANGLE_LIST,
            primitive_restart_enable: 0,
        };
        let viewport = Viewport {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            min_depth: 0.0,
            max_depth: 1.0,
        };
        let scissor = Rect2D {
            offset: [0, 0],
            extent: [1, 1],
        };
        let viewport_state = PipelineViewportStateCreateInfo {
            s_type: ST_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            viewport_count: 1,
            p_viewports: &viewport,
            scissor_count: 1,
            p_scissors: &scissor,
        };
        let rasterization = PipelineRasterizationStateCreateInfo {
            s_type: ST_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            depth_clamp_enable: 0,
            rasterizer_discard_enable: 0,
            polygon_mode: 0,
            cull_mode: 0,
            front_face: 0,
            depth_bias_enable: 0,
            depth_bias_constant_factor: 0.0,
            depth_bias_clamp: 0.0,
            depth_bias_slope_factor: 0.0,
            line_width: 1.0,
        };
        let multisample = PipelineMultisampleStateCreateInfo {
            s_type: ST_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            rasterization_samples: SAMPLE_COUNT_1,
            sample_shading_enable: 0,
            min_sample_shading: 1.0,
            p_sample_mask: ptr::null(),
            alpha_to_coverage_enable: 0,
            alpha_to_one_enable: 0,
        };
        let depth_stencil = PipelineDepthStencilStateCreateInfo {
            s_type: ST_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            depth_test_enable: 0,
            depth_write_enable: 0,
            depth_compare_op: 0,
            depth_bounds_test_enable: 0,
            stencil_test_enable: 0,
            front: StencilOpState::default(),
            back: StencilOpState::default(),
            min_depth_bounds: 0.0,
            max_depth_bounds: 1.0,
        };
        let blend_attachment = PipelineColorBlendAttachmentState {
            blend_enable: 1,
            src_color_blend_factor: BLEND_FACTOR_ONE,
            dst_color_blend_factor: BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
            color_blend_op: BLEND_OP_ADD,
            src_alpha_blend_factor: BLEND_FACTOR_ONE,
            dst_alpha_blend_factor: BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
            alpha_blend_op: BLEND_OP_ADD,
            color_write_mask: COLOR_WRITE_ALL,
        };
        let color_blend = PipelineColorBlendStateCreateInfo {
            s_type: ST_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            logic_op_enable: 0,
            logic_op: 0,
            attachment_count: 1,
            p_attachments: &blend_attachment,
            blend_constants: [0.0; 4],
        };
        let dynamic_states = [0u32, 1]; // viewport, scissor
        let dynamic_state = PipelineDynamicStateCreateInfo {
            s_type: ST_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            dynamic_state_count: if dynamic_viewport { 2 } else { 0 },
            p_dynamic_states: dynamic_states.as_ptr(),
        };
        let pipeline_info = GraphicsPipelineCreateInfo {
            s_type: ST_GRAPHICS_PIPELINE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            stage_count: stages.len() as u32,
            p_stages: stages.as_ptr(),
            p_vertex_input_state: &vertex_input,
            p_input_assembly_state: &input_assembly,
            p_tessellation_state: ptr::null(),
            p_viewport_state: &viewport_state,
            p_rasterization_state: &rasterization,
            p_multisample_state: &multisample,
            p_depth_stencil_state: &depth_stencil,
            p_color_blend_state: &color_blend,
            p_dynamic_state: if dynamic_viewport {
                &dynamic_state as *const _ as *const c_void
            } else {
                ptr::null()
            },
            layout: pipeline_layout,
            render_pass,
            subpass: 0,
            base_pipeline_handle: NULL_HANDLE,
            base_pipeline_index: -1,
        };
        let mut pipeline = NULL_HANDLE;
        check(
            "vkCreateGraphicsPipelines",
            (dev.fns.create_graphics_pipelines)(
                dev.device,
                NULL_HANDLE,
                1,
                &pipeline_info,
                ptr::null(),
                &mut pipeline,
            ),
        )?;
        dev.track(ResourceKind::Pipeline, pipeline);
        Ok((pipeline_layout, pipeline))
    }

    fn create_buffer_untracked(
        dev: &mut DeviceContext,
        memory_props: &PhysicalDeviceMemoryProperties,
        size: u64,
        usage: u32,
        host_visible: bool,
    ) -> Result<(Handle, Handle)> {
        let info = BufferCreateInfo {
            s_type: ST_BUFFER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            size: size.max(4),
            usage,
            sharing_mode: SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
        };
        let mut buffer = NULL_HANDLE;
        check(
            "vkCreateBuffer",
            (dev.fns.create_buffer)(dev.device, &info, ptr::null(), &mut buffer),
        )?;
        let mut reqs = MemoryRequirements::default();
        (dev.fns.get_buffer_memory_requirements)(dev.device, buffer, &mut reqs);
        let (required, preferred) = if host_visible {
            (MEMORY_HOST_VISIBLE, MEMORY_HOST_COHERENT)
        } else {
            (0, MEMORY_DEVICE_LOCAL)
        };
        let type_index = find_memory_type(memory_props, reqs.memory_type_bits, required, preferred)
            .ok_or_else(|| GpuError::Unsupported("no memory type for the buffer".into()))?;
        let alloc = MemoryAllocateInfo {
            s_type: ST_MEMORY_ALLOCATE_INFO,
            p_next: ptr::null(),
            allocation_size: reqs.size,
            memory_type_index: type_index,
        };
        let mut memory = NULL_HANDLE;
        check(
            "vkAllocateMemory",
            (dev.fns.allocate_memory)(dev.device, &alloc, ptr::null(), &mut memory),
        )?;
        check(
            "vkBindBufferMemory",
            (dev.fns.bind_buffer_memory)(dev.device, buffer, memory, 0),
        )?;
        Ok((buffer, memory))
    }

    fn create_texture(
        dev: &mut DeviceContext,
        memory_props: &PhysicalDeviceMemoryProperties,
        width: u32,
        height: u32,
        format: u32,
        staging_size: u64,
    ) -> Result<Texture> {
        let info = ImageCreateInfo {
            s_type: ST_IMAGE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            image_type: IMAGE_TYPE_2D,
            format,
            extent: Extent3D {
                width,
                height,
                depth: 1,
            },
            mip_levels: 1,
            array_layers: 1,
            samples: SAMPLE_COUNT_1,
            tiling: IMAGE_TILING_OPTIMAL,
            usage: IMAGE_USAGE_SAMPLED | IMAGE_USAGE_TRANSFER_DST,
            sharing_mode: SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
            initial_layout: LAYOUT_UNDEFINED,
        };
        let mut image = NULL_HANDLE;
        check(
            "vkCreateImage",
            (dev.fns.create_image)(dev.device, &info, ptr::null(), &mut image),
        )?;
        let mut reqs = MemoryRequirements::default();
        (dev.fns.get_image_memory_requirements)(dev.device, image, &mut reqs);
        let type_index =
            find_memory_type(memory_props, reqs.memory_type_bits, 0, MEMORY_DEVICE_LOCAL)
                .ok_or_else(|| GpuError::Unsupported("no memory type for the texture".into()))?;
        let alloc = MemoryAllocateInfo {
            s_type: ST_MEMORY_ALLOCATE_INFO,
            p_next: ptr::null(),
            allocation_size: reqs.size,
            memory_type_index: type_index,
        };
        let mut memory = NULL_HANDLE;
        check(
            "vkAllocateMemory",
            (dev.fns.allocate_memory)(dev.device, &alloc, ptr::null(), &mut memory),
        )?;
        check(
            "vkBindImageMemory",
            (dev.fns.bind_image_memory)(dev.device, image, memory, 0),
        )?;
        let view_info = ImageViewCreateInfo {
            s_type: ST_IMAGE_VIEW_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            image,
            view_type: IMAGE_VIEW_TYPE_2D,
            format,
            components: [0; 4],
            subresource_range: ImageSubresourceRange {
                aspect_mask: ASPECT_COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
        };
        let mut view = NULL_HANDLE;
        check(
            "vkCreateImageView",
            (dev.fns.create_image_view)(dev.device, &view_info, ptr::null(), &mut view),
        )?;
        let (staging, staging_memory) = create_buffer_untracked(
            dev,
            memory_props,
            staging_size,
            BUFFER_USAGE_TRANSFER_SRC,
            true,
        )?;
        Ok(Texture {
            image,
            memory,
            view,
            staging,
            staging_memory,
            staging_capacity: staging_size,
            width,
            height,
            format,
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

    #[test]
    fn build_vertices_inflates_sdf_but_not_glyph() {
        let quads = [
            GpuQuad::RoundedRect {
                rect: [10.0, 10.0, 20.0, 10.0],
                radius: 99.0, // clamped to half the smaller side: 5
                color: [1.0, 0.0, 0.0, 1.0],
            },
            GpuQuad::Glyph {
                rect: [4.0, 4.0, 16.0, 16.0],
                uv: [0.0, 0.0, 1.0, 1.0],
                color: [0.0, 0.0, 0.0, 1.0],
            },
            GpuQuad::RoundedRect {
                rect: [0.0, 0.0, 0.0, 5.0], // empty: degenerate
                radius: 1.0,
                color: [0.0; 4],
            },
        ];
        let vertices = build_vertices(&quads);
        // Exactly 6 vertices per quad (batch ranges rely on it);
        // the empty quad is degenerate with zero alpha.
        assert_eq!(vertices.len(), 18);
        assert!(vertices[12..].iter().all(|v| v.color[3] == 0.0));
        // SDF quad inflated by 1px; local/half describe the true shape.
        assert_eq!(vertices[0].pos, [9.0, 9.0]);
        assert_eq!(vertices[0].local, [-11.0, -6.0]);
        assert_eq!(vertices[0].half, [10.0, 5.0]);
        assert_eq!(vertices[0].params, [5.0, 0.0]);
        // Glyph quad not inflated, uv corners in TL/TR/BR order.
        assert_eq!(vertices[6].pos, [4.0, 4.0]);
        assert_eq!(vertices[6].uv, [0.0, 0.0]);
        assert_eq!(vertices[7].uv, [1.0, 0.0]);
        assert_eq!(vertices[8].uv, [1.0, 1.0]);
        assert_eq!(vertices[6].params, [0.0, 1.0]);
        assert_eq!(std::mem::size_of::<Vertex>(), 56);
    }

    #[test]
    fn render_inputs_validated_before_touching_vulkan() {
        let glyph = [GpuQuad::Glyph {
            rect: [0.0, 0.0, 8.0, 8.0],
            uv: [0.0, 0.0, 1.0, 1.0],
            color: [0.0, 0.0, 0.0, 1.0],
        }];
        // Glyph without atlas.
        assert!(matches!(
            render_quads_offscreen(8, 8, [1.0; 4], &glyph, None),
            Err(GpuError::InvalidInput(_))
        ));
        // Atlas size mismatch.
        let bad_atlas = GlyphAtlas {
            width: 4,
            height: 4,
            alpha: vec![0; 3],
        };
        assert!(matches!(
            render_quads_offscreen(8, 8, [1.0; 4], &glyph, Some(&bad_atlas)),
            Err(GpuError::InvalidInput(_))
        ));
        // Non-finite / negative quad.
        let bad_quad = [GpuQuad::RoundedRect {
            rect: [0.0, 0.0, -1.0, 4.0],
            radius: f32::NAN,
            color: [0.0; 4],
        }];
        assert!(matches!(
            render_quads_offscreen(8, 8, [1.0; 4], &bad_quad, None),
            Err(GpuError::InvalidInput(_))
        ));
        assert!(matches!(
            render_quads_offscreen(0, 8, [1.0; 4], &[], None),
            Err(GpuError::InvalidInput(_))
        ));
    }

    /// Synthetic 16x16 glyph coverage: a diagonal band with soft edges,
    /// so sampling/blending mistakes show up as pixel differences.
    fn test_atlas() -> GlyphAtlas {
        let mut alpha = vec![0u8; 16 * 16];
        for y in 0..16 {
            for x in 0..16 {
                let d = (x as i32 - y as i32).abs();
                alpha[y * 16 + x] = match d {
                    0..=2 => 255,
                    3 => 170,
                    4 => 85,
                    _ => 0,
                };
            }
        }
        GlyphAtlas {
            width: 16,
            height: 16,
            alpha,
        }
    }

    #[test]
    fn render_quads_matches_cpu_painter() {
        use crate::{Framebuffer, Painter};
        use foundation::{Color, Rect};

        let (w, h) = (64u32, 48u32);
        let atlas = test_atlas();
        // Fractional position/radius exercises SDF anti-aliasing; the
        // translucent overlap and glyph exercise premultiplied blending.
        let quads = [
            GpuQuad::RoundedRect {
                rect: [6.5, 5.25, 34.0, 24.0],
                radius: 7.5,
                color: [0.15, 0.35, 0.85, 1.0],
            },
            GpuQuad::RoundedRect {
                rect: [24.75, 18.5, 30.0, 22.0],
                radius: 4.0,
                color: [0.9, 0.25, 0.1, 0.55],
            },
            GpuQuad::Glyph {
                rect: [40.0, 4.0, 16.0, 16.0],
                uv: [0.0, 0.0, 1.0, 1.0],
                color: [0.05, 0.05, 0.05, 0.9],
            },
        ];
        let result = match render_quads_offscreen(w, h, [1.0, 1.0, 1.0, 1.0], &quads, Some(&atlas))
        {
            Ok(result) => result,
            Err(GpuError::Unsupported(why)) => {
                eprintln!("skipping GPU pipeline assertions: {why}");
                return;
            }
            Err(other) => panic!("render should succeed or be Unsupported, got {other}"),
        };
        eprintln!("rendered quads on {}", result.device_name);
        assert_eq!(result.pixels.len(), (w * h) as usize);

        // Same scene on the CPU painter.
        let mut fb = Framebuffer::new(w, h);
        fb.fill(Color::WHITE);
        {
            let mut painter = Painter::new(&mut fb);
            painter.rounded_rect(
                Rect::new(6.5, 5.25, 34.0, 24.0),
                7.5,
                Color::rgba(38, 89, 217, 255),
            );
            painter.rounded_rect(
                Rect::new(24.75, 18.5, 30.0, 22.0),
                4.0,
                Color::rgba(230, 64, 26, 140),
            );
        }
        // Glyph: integer-aligned 1:1 with the atlas, so linear sampling
        // at pixel centers returns exact texels.
        let glyph_color = Color::rgba(13, 13, 13, 230);
        for y in 0..16i32 {
            for x in 0..16i32 {
                let coverage = atlas.alpha[(y * 16 + x) as usize] as f32 / 255.0;
                fb.set_pixel(40 + x, 4 + y, glyph_color.scale_alpha(coverage));
            }
        }

        let mut max_diff = 0i32;
        let mut differing = 0usize;
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let gpu = result.pixels[(y as u32 * w + x as u32) as usize];
                let cpu = fb.get_pixel(x, y);
                let cpu = [cpu.r, cpu.g, cpu.b, cpu.a];
                let diff = (0..4)
                    .map(|ch| (i32::from(gpu[ch]) - i32::from(cpu[ch])).abs())
                    .max()
                    .unwrap();
                max_diff = max_diff.max(diff);
                if diff > 0 {
                    differing += 1;
                }
                assert!(
                    diff <= 3,
                    "pixel ({x},{y}): gpu {gpu:?} vs cpu {cpu:?} (diff {diff})"
                );
            }
        }
        eprintln!("gpu vs cpu: max channel diff {max_diff}, {differing} pixels differ at all");
    }

    #[test]
    fn render_border_line_shadow_gradient_match_cpu() {
        use crate::{Framebuffer, Painter};
        use foundation::{Color, Point, Rect};
        // The slice-2 quad types vs the CPU painter, pixel by pixel.
        let (w, h) = (120u32, 90u32);
        let quads = [
            GpuQuad::Shadow {
                rect: [20.0, 20.0, 60.0, 40.0],
                radius: 8.0,
                offset: [0.0, 4.0],
                blur: 12.0,
                color: [0.0, 0.0, 0.0, 120.0 / 255.0],
            },
            GpuQuad::Gradient {
                rect: [20.0, 20.0, 60.0, 40.0],
                radius: 8.0,
                top: [1.0, 1.0, 1.0, 1.0],
                bottom: [200.0 / 255.0, 210.0 / 255.0, 230.0 / 255.0, 1.0],
            },
            GpuQuad::Border {
                rect: [20.0, 20.0, 60.0, 40.0],
                radius: 8.0,
                width: 1.5,
                color: [90.0 / 255.0, 90.0 / 255.0, 90.0 / 255.0, 1.0],
            },
            GpuQuad::Line {
                from: [25.0, 55.0],
                to: [75.0, 30.0],
                width: 3.0,
                color: [200.0 / 255.0, 40.0 / 255.0, 40.0 / 255.0, 1.0],
            },
        ];
        let result = match render_quads_offscreen(
            w,
            h,
            [240.0 / 255.0, 240.0 / 255.0, 240.0 / 255.0, 1.0],
            &quads,
            None,
        ) {
            Ok(result) => result,
            Err(GpuError::Unsupported(why)) => {
                eprintln!("skipping GPU quad-type comparison: {why}");
                return;
            }
            Err(other) => panic!("render should succeed or be Unsupported, got {other}"),
        };
        let mut fb = Framebuffer::new(w, h);
        fb.fill(Color::rgb(240, 240, 240));
        {
            let mut p = Painter::new(&mut fb);
            p.shadow(
                Rect::new(20.0, 20.0, 60.0, 40.0),
                8.0,
                Point::new(0.0, 4.0),
                12.0,
                Color::rgba(0, 0, 0, 120),
            );
            p.rounded_rect_gradient(
                Rect::new(20.0, 20.0, 60.0, 40.0),
                8.0,
                Color::WHITE,
                Color::rgb(200, 210, 230),
            );
            p.border(
                Rect::new(20.0, 20.0, 60.0, 40.0),
                8.0,
                1.5,
                Color::rgb(90, 90, 90),
            );
            p.line(
                Point::new(25.0, 55.0),
                Point::new(75.0, 30.0),
                3.0,
                Color::rgb(200, 40, 40),
            );
        }
        let mut max_diff = 0i32;
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let gpu = result.pixels[(y as u32 * w + x as u32) as usize];
                let cpu = fb.get_pixel(x, y);
                let cpu = [cpu.r, cpu.g, cpu.b, cpu.a];
                let diff = (0..4)
                    .map(|ch| (i32::from(gpu[ch]) - i32::from(cpu[ch])).abs())
                    .max()
                    .unwrap();
                if diff > 4 {
                    eprintln!("  diff {diff} at ({x},{y}): gpu {gpu:?} cpu {cpu:?}");
                }
                max_diff = max_diff.max(diff);
            }
        }
        eprintln!("quad types gpu vs cpu: max channel diff {max_diff}");
        assert!(max_diff <= 4, "max channel diff {max_diff}");
    }

    #[test]
    fn render_image_quad_tints_and_blends() {
        // 2x1 image: opaque red, half-transparent green.
        let image = GpuImage {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 128],
        };
        let quads = [GpuQuad::Image {
            rect: [0.0, 0.0, 4.0, 2.0],
            uv: [0.0, 0.0, 1.0, 1.0],
            color: [1.0, 1.0, 1.0, 1.0],
        }];
        // Image quad without a texture is rejected before Vulkan.
        assert!(matches!(
            render_quads_offscreen_image(4, 2, [1.0; 4], &quads, None, None),
            Err(GpuError::InvalidInput(_))
        ));
        match render_quads_offscreen_image(4, 2, [1.0; 4], &quads, None, Some(&image)) {
            Ok(result) => {
                // Left half red, right half green at 50% over white.
                assert_eq!(result.pixels[0], [255, 0, 0, 255]);
                let right = result.pixels[3];
                assert!(right[0] > 100 && right[0] < 160, "right {right:?}");
                assert_eq!(right[1], 255);
                assert!(right[2] > 100 && right[2] < 160, "right {right:?}");
            }
            Err(GpuError::Unsupported(why)) => {
                eprintln!("skipping GPU image assertions: {why}");
            }
            Err(other) => panic!("render should succeed or be Unsupported, got {other}"),
        }
    }

    #[test]
    fn render_quads_empty_and_translucent_clear() {
        // No quads: just the clear color, un-premultiplied on readback.
        match render_quads_offscreen(4, 3, [0.8, 0.4, 0.2, 0.5], &[], None) {
            Ok(result) => {
                for pixel in &result.pixels {
                    let expected = [204i32, 102, 51, 128];
                    for ch in 0..4 {
                        let diff = (i32::from(pixel[ch]) - expected[ch]).abs();
                        assert!(diff <= 2, "pixel {pixel:?} channel {ch} diff {diff}");
                    }
                }
            }
            Err(GpuError::Unsupported(why)) => {
                eprintln!("skipping GPU pipeline assertions: {why}");
            }
            Err(other) => panic!("render should succeed or be Unsupported, got {other}"),
        }
    }
    #[test]
    fn validate_batches_rejects_overflow_and_gaps() {
        let batch = |start: u32, count: u32| QuadBatch {
            clip: [0, 0, 10, 10],
            start,
            count,
        };
        assert!(validate_batches(2, &[batch(0, 2)]).is_ok());
        assert!(validate_batches(2, &[batch(0, u32::MAX)]).is_err());
        assert!(validate_batches(2, &[batch(1, 1)]).is_err());
        assert!(validate_batches(2, &[batch(0, 1)]).is_err());
        assert!(validate_batches(0, &[]).is_ok());
        let mut bad_clip = batch(0, 1);
        bad_clip.clip = [0, 0, -1, 10];
        assert!(validate_batches(1, &[bad_clip]).is_err());
    }
}
