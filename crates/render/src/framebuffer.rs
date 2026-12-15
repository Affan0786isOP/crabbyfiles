//! A CPU pixel buffer: `width * height` ARGB `u32`s, row-major.

use foundation::Color;

/// An in-memory image the painter draws into and the platform layer blits
/// to the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Framebuffer {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
    /// Reusable glass-backdrop snapshot buffer. Lives here (not in the
    /// per-frame Painter) so its capacity survives across frames and
    /// panels: glass chrome never allocates after the first frame.
    glass_scratch: Vec<Color>,
}

impl Framebuffer {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; (width as usize) * (height as usize)],
            glass_scratch: Vec::new(),
        }
    }

    /// Take the reusable glass snapshot buffer (capacity retained).
    pub fn take_glass_scratch(&mut self) -> Vec<Color> {
        std::mem::take(&mut self.glass_scratch)
    }

    /// Return the glass snapshot buffer for reuse next panel/frame.
    pub fn put_glass_scratch(&mut self, scratch: Vec<Color>) {
        if scratch.capacity() > self.glass_scratch.capacity() {
            self.glass_scratch = scratch;
        }
    }

    /// Capacity of the retained glass snapshot buffer (tests/metrics).
    pub fn glass_scratch_capacity(&self) -> usize {
        self.glass_scratch.capacity()
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u32] {
        &mut self.pixels
    }

    /// Resize, discarding previous contents.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.pixels = vec![0; (width as usize) * (height as usize)];
    }

    /// Fill every pixel with a color (no blending).
    pub fn fill(&mut self, color: Color) {
        self.pixels.fill(color.to_argb_u32());
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            None
        } else {
            Some((y as usize) * (self.width as usize) + (x as usize))
        }
    }

    /// Read a pixel; out-of-bounds returns transparent.
    pub fn get_pixel(&self, x: i32, y: i32) -> Color {
        match self.index(x, y) {
            Some(i) => Color::from_argb_u32(self.pixels[i]),
            None => Color::TRANSPARENT,
        }
    }

    /// Alpha-blend `color` over the pixel at (x, y). Out-of-bounds writes
    /// are ignored.
    pub fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
        if color.a == 0 {
            return;
        }
        if let Some(i) = self.index(x, y) {
            if color.a == 255 {
                self.pixels[i] = color.to_argb_u32();
            } else {
                let dst = Color::from_argb_u32(self.pixels[i]);
                self.pixels[i] = color.blend_over(dst).to_argb_u32();
            }
        }
    }

    /// Write a pixel without blending. Out-of-bounds writes are ignored.
    pub fn set_pixel_raw(&mut self, x: i32, y: i32, color: Color) {
        if let Some(i) = self.index(x, y) {
            self.pixels[i] = color.to_argb_u32();
        }
    }

    /// Fill the horizontal span `x0..x1` on row `y` without blending.
    /// Out-of-bounds parts are clipped. This is the painter's hot path:
    /// one slice fill instead of per-pixel bounds checks.
    pub fn fill_span(&mut self, y: i32, x0: i32, x1: i32, color: Color) {
        if y < 0 || y >= self.height as i32 {
            return;
        }
        let x0 = x0.max(0);
        let x1 = x1.min(self.width as i32);
        if x1 <= x0 {
            return;
        }
        let row = y as usize * self.width as usize;
        self.pixels[row + x0 as usize..row + x1 as usize].fill(color.to_argb_u32());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_fill_and_read() {
        let mut fb = Framebuffer::new(4, 3);
        assert_eq!(fb.width(), 4);
        assert_eq!(fb.height(), 3);
        assert_eq!(fb.pixels().len(), 12);
        fb.fill(Color::rgb(10, 20, 30));
        assert_eq!(fb.get_pixel(0, 0), Color::rgb(10, 20, 30));
        assert_eq!(fb.get_pixel(3, 2), Color::rgb(10, 20, 30));
        assert_eq!(fb.get_pixel(4, 0), Color::TRANSPARENT);
        assert_eq!(fb.get_pixel(-1, 0), Color::TRANSPARENT);
    }

    #[test]
    fn set_pixel_blends() {
        let mut fb = Framebuffer::new(2, 2);
        fb.fill(Color::BLACK);
        fb.set_pixel(0, 0, Color::rgba(255, 255, 255, 128));
        let p = fb.get_pixel(0, 0);
        assert!((p.r as i32 - 128).abs() <= 1);
        assert_eq!(p.a, 255);
        // Opaque write replaces.
        fb.set_pixel(0, 0, Color::rgb(255, 0, 0));
        assert_eq!(fb.get_pixel(0, 0), Color::rgb(255, 0, 0));
        // Transparent write is a no-op.
        fb.set_pixel(0, 0, Color::TRANSPARENT);
        assert_eq!(fb.get_pixel(0, 0), Color::rgb(255, 0, 0));
    }

    #[test]
    fn out_of_bounds_writes_ignored() {
        let mut fb = Framebuffer::new(2, 2);
        fb.set_pixel(-1, 0, Color::WHITE);
        fb.set_pixel(0, 5, Color::WHITE);
        fb.set_pixel_raw(100, 100, Color::WHITE);
        assert!(fb.pixels().iter().all(|&p| p == 0));
    }

    #[test]
    fn resize_discards() {
        let mut fb = Framebuffer::new(2, 2);
        fb.fill(Color::WHITE);
        fb.resize(3, 1);
        assert_eq!(fb.pixels().len(), 3);
        assert_eq!(fb.get_pixel(0, 0), Color::TRANSPARENT);
    }
}
