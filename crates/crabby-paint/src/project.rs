//! Layered Crabby Paint project format (`.crabbypaint`): the
//! save/reopen format that preserves what PNG/BMP export flattens
//! away — layer names, order, visibility, opacity, blend modes,
//! masks and the active layer.
//!
//! Format v1 (all integers little-endian, no compression —
//! honest and simple; a 960x640 two-layer project is ~5 MB):
//! magic, width, height, active layer and layer count as u32s;
//! per layer a length-prefixed UTF-8 name, visibility byte,
//! opacity in milli-units, blend index, optional mask bytes and
//! ARGB pixels; then a u64 FNV-1a checksum of all before it.
//!
//! Decoding is defensive: dimensions, layer count, name length
//! and total pixels are capped before allocating, every read is
//! bounds-checked, and a checksum mismatch or trailing garbage
//! is an error, never a panic or a half-loaded document.

use crate::canvas::Canvas;
use crate::document::{BlendMode, Document, Layer};

pub const PROJECT_EXTENSION: &str = "crabbypaint";
const MAGIC: &[u8] = b"CRABBYPAINT1\n";
const MAX_DIM: u32 = 16_384;
const MAX_LAYERS: u32 = 64;
const MAX_NAME: usize = 256;
/// 256 megapixels across all layers (~1 GB of ARGB worst case is
/// still refused well before allocation by the byte-length check).
const MAX_TOTAL_PIXELS: u64 = 256_000_000;

fn fnv1a(data: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn is_project(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

pub fn encode_project(doc: &Document) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&doc.width.to_le_bytes());
    out.extend_from_slice(&doc.height.to_le_bytes());
    out.extend_from_slice(&(doc.active as u32).to_le_bytes());
    out.extend_from_slice(&(doc.layers.len() as u32).to_le_bytes());
    for layer in &doc.layers {
        let name = layer.name.as_bytes();
        let name = &name[..name.len().min(MAX_NAME)];
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(name);
        out.push(layer.visible as u8);
        let milli = (layer.opacity.clamp(0.0, 1.0) * 1000.0).round() as u16;
        out.extend_from_slice(&milli.to_le_bytes());
        let blend = BlendMode::ALL
            .iter()
            .position(|m| *m == layer.blend)
            .unwrap_or(0) as u8;
        out.push(blend);
        match &layer.mask {
            Some(mask) if mask.len() == layer.canvas.pixels.len() => {
                out.push(1);
                out.extend_from_slice(mask);
            }
            _ => out.push(0),
        }
        for px in &layer.canvas.pixels {
            out.extend_from_slice(&px.to_le_bytes());
        }
    }
    let sum = fnv1a(&out);
    out.extend_from_slice(&sum.to_le_bytes());
    out
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|e| *e <= self.data.len())
            .ok_or_else(|| "project file is truncated".to_string())?;
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
}

pub fn decode_project(bytes: &[u8]) -> Result<Document, String> {
    if !is_project(bytes) {
        return Err("not a Crabby Paint project (bad magic)".into());
    }
    if bytes.len() < MAGIC.len() + 8 {
        return Err("project file is truncated".into());
    }
    let (body, sum_bytes) = bytes.split_at(bytes.len() - 8);
    let stored = u64::from_le_bytes(sum_bytes.try_into().unwrap());
    if fnv1a(body) != stored {
        return Err("project file is corrupt (checksum mismatch)".into());
    }
    let mut r = Reader {
        data: body,
        pos: MAGIC.len(),
    };
    let width = r.u32()?;
    let height = r.u32()?;
    if width == 0 || height == 0 || width > MAX_DIM || height > MAX_DIM {
        return Err(format!("project dimensions {width}x{height} out of range"));
    }
    let active = r.u32()? as usize;
    let layer_count = r.u32()?;
    if layer_count == 0 || layer_count > MAX_LAYERS {
        return Err(format!("project layer count {layer_count} out of range"));
    }
    let pixels_per_layer = width as u64 * height as u64;
    if pixels_per_layer * layer_count as u64 > MAX_TOTAL_PIXELS {
        return Err("project is too large to load safely".into());
    }
    let n = pixels_per_layer as usize;
    let mut layers = Vec::with_capacity(layer_count as usize);
    for _ in 0..layer_count {
        let name_len = r.u16()? as usize;
        if name_len > MAX_NAME {
            return Err("project layer name too long".into());
        }
        let name = String::from_utf8_lossy(r.take(name_len)?).into_owned();
        let visible = r.u8()? != 0;
        let opacity = (r.u16()? as f32 / 1000.0).clamp(0.0, 1.0);
        let blend = BlendMode::ALL
            .get(r.u8()? as usize)
            .copied()
            .unwrap_or(BlendMode::Normal);
        let mask = if r.u8()? != 0 {
            Some(r.take(n)?.to_vec())
        } else {
            None
        };
        let raw = r.take(n * 4)?;
        let mut pixels = Vec::with_capacity(n);
        for i in 0..n {
            pixels.push(u32::from_le_bytes(
                raw[i * 4..i * 4 + 4].try_into().unwrap(),
            ));
        }
        let canvas = Canvas::from_pixels(width, height, pixels)
            .ok_or_else(|| "project layer pixel count mismatch".to_string())?;
        layers.push(Layer {
            name,
            canvas,
            visible,
            opacity,
            blend,
            mask,
        });
    }
    if r.pos != body.len() {
        return Err("project file has trailing garbage".into());
    }
    Ok(Document {
        width,
        height,
        active: active.min(layers.len() - 1),
        layers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Document {
        let mut doc = Document::new(8, 6, 0xffff_ffff);
        doc.layers[0].name = "Background".into();
        doc.add_layer();
        doc.layers[1].name = "Ink \u{2014} top".into();
        doc.layers[1].opacity = 0.5;
        doc.layers[1].blend = BlendMode::Multiply;
        doc.layers[1].visible = false;
        doc.layers[1].canvas.pixels[3 * 8 + 2] = 0x80f0_6423;
        doc.layers[1].add_mask(255);
        doc.layers[1].paint_mask_stamp(2.0, 3.0, 2.0, 0, 1.0);
        doc.active = 1;
        doc
    }

    #[test]
    fn project_round_trips_layers_masks_and_blend() {
        let doc = sample();
        let bytes = encode_project(&doc);
        assert!(is_project(&bytes));
        let back = decode_project(&bytes).unwrap();
        assert_eq!(back.width, 8);
        assert_eq!(back.active, 1);
        assert_eq!(back.layers.len(), 2);
        assert_eq!(back.layers[1].name, "Ink \u{2014} top");
        assert_eq!(back.layers[1].opacity, 0.5);
        assert_eq!(back.layers[1].blend, BlendMode::Multiply);
        assert!(!back.layers[1].visible);
        assert_eq!(back.layers[1].canvas.get(2, 3), Some(0x80f0_6423));
        assert!(back.layers[1].has_mask());
        assert!(back.layers[1].mask_at(2, 3) < 255);
        assert_eq!(back.flatten().pixels, doc.flatten().pixels);
    }

    #[test]
    fn corrupt_and_truncated_projects_are_rejected() {
        let bytes = encode_project(&sample());
        assert!(decode_project(&bytes[..bytes.len() / 2]).is_err());
        let mut flipped = bytes.clone();
        let mid = flipped.len() / 2;
        flipped[mid] ^= 0xff;
        assert!(decode_project(&flipped).unwrap_err().contains("checksum"));
        assert!(decode_project(b"PNG....").is_err());
        assert!(!is_project(b"PNG...."));
    }
}
