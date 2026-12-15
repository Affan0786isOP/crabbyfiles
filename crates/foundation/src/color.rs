//! RGBA color with alpha compositing.
//!
//! Channels are 8-bit, non-premultiplied, in sRGB space. Compositing is
//! standard source-over performed in a linear-ish approximation: we blend
//! in sRGB space directly, which matches how most UI toolkits composite
//! and keeps the math cheap and predictable.

/// An RGBA color, 8 bits per channel, non-premultiplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// From a packed `0xAARRGGBB` word (the framebuffer pixel format).
    pub const fn from_argb_u32(value: u32) -> Self {
        Self {
            a: (value >> 24) as u8,
            r: (value >> 16) as u8,
            g: (value >> 8) as u8,
            b: value as u8,
        }
    }

    /// Packed `0xAARRGGBB` word.
    pub const fn to_argb_u32(self) -> u32 {
        ((self.a as u32) << 24) | ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    /// Parse a hex color: `#RGB`, `#RRGGBB`, or `#RRGGBBAA`.
    /// The leading `#` is optional. Returns `None` on malformed input.
    pub fn from_hex(s: &str) -> Option<Color> {
        let hex = s.strip_prefix('#').unwrap_or(s);
        let digit = |c: u8| -> Option<u8> {
            match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            }
        };
        let bytes = hex.as_bytes();
        let pair = |i: usize| -> Option<u8> { Some(digit(bytes[i])? * 16 + digit(bytes[i + 1])?) };
        match bytes.len() {
            3 => {
                let r = digit(bytes[0])?;
                let g = digit(bytes[1])?;
                let b = digit(bytes[2])?;
                Some(Color::rgb(r * 17, g * 17, b * 17))
            }
            6 => Some(Color::rgb(pair(0)?, pair(2)?, pair(4)?)),
            8 => Some(Color::rgba(pair(0)?, pair(2)?, pair(4)?, pair(6)?)),
            _ => None,
        }
    }

    /// `#RRGGBB` if opaque, otherwise `#RRGGBBAA`.
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn with_alpha(self, a: u8) -> Color {
        Color { a, ..self }
    }

    /// Scale alpha by `factor` in `0.0..=1.0` (used for anti-alias coverage).
    pub fn scale_alpha(self, factor: f32) -> Color {
        let a = (self.a as f32 * factor.clamp(0.0, 1.0)).round();
        Color { a: a as u8, ..self }
    }

    pub fn is_opaque(self) -> bool {
        self.a == 255
    }

    pub fn is_transparent(self) -> bool {
        self.a == 0
    }

    /// Source-over composite: `self` painted over `dst`.
    pub fn blend_over(self, dst: Color) -> Color {
        if self.a == 255 {
            return self;
        }
        if self.a == 0 {
            return dst;
        }
        let sa = self.a as f32 / 255.0;
        let da = dst.a as f32 / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 0.0 {
            return Color::TRANSPARENT;
        }
        let channel = |s: u8, d: u8| -> u8 {
            let v = (s as f32 * sa + d as f32 * da * (1.0 - sa)) / out_a;
            v.round().clamp(0.0, 255.0) as u8
        };
        Color {
            r: channel(self.r, dst.r),
            g: channel(self.g, dst.g),
            b: channel(self.b, dst.b),
            a: (out_a * 255.0).round() as u8,
        }
    }

    /// Linear interpolation toward `other`; `t` in `0.0..=1.0`.
    pub fn lerp(self, other: Color, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let channel = |a: u8, b: u8| -> u8 { (a as f32 + (b as f32 - a as f32) * t).round() as u8 };
        Color {
            r: channel(self.r, other.r),
            g: channel(self.g, other.g),
            b: channel(self.b, other.b),
            a: channel(self.a, other.a),
        }
    }

    /// Perceived luminance in `0.0..=1.0` (Rec. 709 coefficients).
    pub fn luminance(self) -> f32 {
        (0.2126 * self.r as f32 + 0.7152 * self.g as f32 + 0.0722 * self.b as f32) / 255.0
    }

    /// WCAG 2.x relative luminance (linearized sRGB), `0.0..=1.0`.
    /// Alpha is ignored: composite translucent colors over their
    /// backdrop with `blend_over` before measuring.
    pub fn relative_luminance(self) -> f32 {
        fn linear(c: u8) -> f32 {
            let c = c as f32 / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// WCAG 2.x contrast ratio against `other`, `1.0..=21.0`.
    /// AA for normal text requires >= 4.5.
    pub fn contrast_ratio(self, other: Color) -> f32 {
        let (a, b) = (self.relative_luminance(), other.relative_luminance());
        let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }
}

impl Default for Color {
    fn default() -> Self {
        Color::TRANSPARENT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing() {
        assert_eq!(Color::from_hex("#FF8000"), Some(Color::rgb(255, 128, 0)));
        assert_eq!(Color::from_hex("ff8000"), Some(Color::rgb(255, 128, 0)));
        assert_eq!(Color::from_hex("#F80"), Some(Color::rgb(255, 136, 0)));
        assert_eq!(
            Color::from_hex("#FF800040"),
            Some(Color::rgba(255, 128, 0, 64))
        );
        assert_eq!(Color::from_hex("#GGGGGG"), None);
        assert_eq!(Color::from_hex("#12345"), None);
        assert_eq!(Color::from_hex(""), None);
        assert_eq!(Color::from_hex("#"), None);
    }

    #[test]
    fn hex_round_trip() {
        for c in [
            Color::rgb(0, 0, 0),
            Color::rgb(255, 255, 255),
            Color::rgb(18, 52, 86),
            Color::rgba(18, 52, 86, 128),
        ] {
            assert_eq!(Color::from_hex(&c.to_hex()), Some(c));
        }
        assert_eq!(Color::rgb(255, 128, 0).to_hex(), "#FF8000");
    }

    #[test]
    fn argb_packing_round_trip() {
        let c = Color::rgba(0x12, 0x34, 0x56, 0x78);
        assert_eq!(c.to_argb_u32(), 0x7812_3456);
        assert_eq!(Color::from_argb_u32(0x7812_3456), c);
    }

    #[test]
    fn blend_opaque_and_transparent() {
        let red = Color::rgb(255, 0, 0);
        let blue = Color::rgb(0, 0, 255);
        assert_eq!(red.blend_over(blue), red);
        assert_eq!(Color::TRANSPARENT.blend_over(blue), blue);
        assert_eq!(red.blend_over(Color::TRANSPARENT), red);
    }

    #[test]
    fn blend_half_alpha() {
        // 50% white over opaque black -> mid gray, fully opaque.
        let half_white = Color::rgba(255, 255, 255, 128);
        let out = half_white.blend_over(Color::BLACK);
        assert_eq!(out.a, 255);
        assert!((out.r as i32 - 128).abs() <= 1);
        assert_eq!(out.r, out.g);
        assert_eq!(out.g, out.b);
    }

    #[test]
    fn blend_translucent_over_translucent() {
        let a = Color::rgba(255, 0, 0, 128);
        let b = Color::rgba(0, 0, 255, 128);
        let out = a.blend_over(b);
        // out alpha = 0.5 + 0.5*0.5 = 0.75 -> 191
        assert!((out.a as i32 - 191).abs() <= 1);
        assert!(out.r > out.b); // source dominates
    }

    #[test]
    fn lerp_and_alpha_scaling() {
        assert_eq!(Color::BLACK.lerp(Color::WHITE, 0.0), Color::BLACK);
        assert_eq!(Color::BLACK.lerp(Color::WHITE, 1.0), Color::WHITE);
        let mid = Color::BLACK.lerp(Color::WHITE, 0.5);
        assert!((mid.r as i32 - 128).abs() <= 1);
        assert_eq!(Color::WHITE.scale_alpha(0.5).a, 128);
        assert_eq!(Color::WHITE.scale_alpha(2.0).a, 255);
        assert_eq!(Color::WHITE.with_alpha(10).a, 10);
    }

    #[test]
    fn wcag_contrast_ratio() {
        assert!((Color::BLACK.contrast_ratio(Color::WHITE) - 21.0).abs() < 0.01);
        assert!((Color::WHITE.contrast_ratio(Color::WHITE) - 1.0).abs() < 0.001);
        // #767676 on white is the canonical lightest AA-passing gray (4.54:1).
        let gray = Color::rgb(0x76, 0x76, 0x76);
        assert!((gray.contrast_ratio(Color::WHITE) - 4.54).abs() < 0.02);
        assert_eq!(
            gray.contrast_ratio(Color::WHITE),
            Color::WHITE.contrast_ratio(gray)
        );
    }

    #[test]
    fn luminance() {
        assert_eq!(Color::BLACK.luminance(), 0.0);
        assert!((Color::WHITE.luminance() - 1.0).abs() < 0.001);
        assert!(Color::rgb(0, 255, 0).luminance() > Color::rgb(0, 0, 255).luminance());
    }
}
