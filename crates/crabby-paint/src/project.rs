//! Layered Crabby Paint project format (`.crabbypaint`): the
//! save/reopen format that preserves what PNG/BMP export flattens
//! away — layer names, order, visibility, opacity, blend modes,
//! masks, retained editable text objects, adjustment layers
//! and the active layer.
//!
//! Format v3 (all integers little-endian, no compression —
//! honest and simple; a 960x640 two-layer project is ~5 MB):
//! magic, width, height, active layer and layer count as u32s,
//! next text-object id as u64; per layer a length-prefixed
//! UTF-8 name, visibility byte, opacity in milli-units, blend
//! index, optional mask bytes, ARGB pixels, then its text
//! objects (id, position/size/bounds as f32 bits, bold,
//! colour, family + content strings, and the cropped glyph
//! raster so the project displays identically without the
//! font installed); per layer then an adjustment tag byte
//! (0 = pixel layer, 1..=6 = adjustment kind) plus its two
//! f32 parameters; then a u64 FNV-1a checksum of all before
//! it. Format v1 files (no text objects) and v2 files (no
//! adjustment layers) still decode; v3 files need a build
//! that knows adjustment layers.
//!
//! Decoding is defensive: dimensions, layer count, name length
//! and total pixels are capped before allocating, every read is
//! bounds-checked, and a checksum mismatch or trailing garbage
//! is an error, never a panic or a half-loaded document.

use crate::canvas::Canvas;
use crate::document::{Adjustment, BlendMode, Document, Layer, TextObject};
use crate::text_tool::{clamp_text_size, TEXT_MAX_CHARS};

pub const PROJECT_EXTENSION: &str = "crabbypaint";
const MAGIC: &[u8] = b"CRABBYPAINT3\n";
const MAGIC_V2: &[u8] = b"CRABBYPAINT2\n";
const MAGIC_V1: &[u8] = b"CRABBYPAINT1\n";
const MAX_DIM: u32 = 16_384;
const MAX_LAYERS: u32 = 64;
const MAX_NAME: usize = 256;
/// 256 megapixels across all layers (~1 GB of ARGB worst case is
/// still refused well before allocation by the byte-length check).
const MAX_TOTAL_PIXELS: u64 = 256_000_000;
/// Text-object caps on decode (per layer / per string): a
/// hand-crafted file cannot make us allocate unboundedly.
const MAX_TEXT_OBJECTS_PER_LAYER: u32 = 512;
const MAX_FAMILY_BYTES: usize = 256;

fn fnv1a(data: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn is_project(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC) || bytes.starts_with(MAGIC_V2) || bytes.starts_with(MAGIC_V1)
}

/// Adjustment <-> (tag, param1, param2) for the v3 layer tail.
/// Unknown tags on decode are an error, never a silent pixel
/// layer: dropping an effect would change the image quietly.
fn adjustment_to_tag(adjustment: Option<Adjustment>) -> (u8, f32, f32) {
    match adjustment {
        None => (0, 0.0, 0.0),
        Some(Adjustment::Invert) => (1, 0.0, 0.0),
        Some(Adjustment::Grayscale) => (2, 0.0, 0.0),
        Some(Adjustment::Sepia) => (3, 0.0, 0.0),
        Some(Adjustment::BrightnessContrast {
            brightness,
            contrast,
        }) => (4, brightness, contrast),
        Some(Adjustment::Saturation { scale }) => (5, scale, 0.0),
        Some(Adjustment::HueShift { degrees }) => (6, degrees, 0.0),
    }
}

fn adjustment_from_tag(tag: u8, p1: f32, p2: f32) -> Result<Option<Adjustment>, String> {
    let adjustment = match tag {
        0 => None,
        1 => Some(Adjustment::Invert),
        2 => Some(Adjustment::Grayscale),
        3 => Some(Adjustment::Sepia),
        4 => Some(Adjustment::BrightnessContrast {
            brightness: p1,
            contrast: p2,
        }),
        5 => Some(Adjustment::Saturation { scale: p1 }),
        6 => Some(Adjustment::HueShift { degrees: p1 }),
        other => {
            return Err(format!(
                "project adjustment kind {other} is not understood by this build"
            ))
        }
    };
    // Sanitized on load: out-of-range / non-finite parameters
    // in a hand-crafted file clamp instead of poisoning flatten.
    Ok(adjustment.map(|a| a.sanitized()))
}

pub fn encode_project(doc: &Document) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&doc.width.to_le_bytes());
    out.extend_from_slice(&doc.height.to_le_bytes());
    out.extend_from_slice(&(doc.active as u32).to_le_bytes());
    out.extend_from_slice(&(doc.layers.len() as u32).to_le_bytes());
    out.extend_from_slice(&doc.next_text_id.to_le_bytes());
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
        out.extend_from_slice(&(layer.text_objects.len() as u32).to_le_bytes());
        for obj in &layer.text_objects {
            out.extend_from_slice(&obj.id.to_le_bytes());
            for v in [obj.x, obj.y, obj.size, obj.width, obj.height] {
                out.extend_from_slice(&v.to_bits().to_le_bytes());
            }
            out.push(obj.bold as u8);
            out.extend_from_slice(&obj.color.to_le_bytes());
            // Truncate on a char boundary so our own file
            // always decodes as UTF-8.
            let mut family_len = obj.family.len().min(MAX_FAMILY_BYTES);
            while family_len > 0 && !obj.family.is_char_boundary(family_len) {
                family_len -= 1;
            }
            let family = &obj.family.as_bytes()[..family_len];
            out.extend_from_slice(&(family.len() as u16).to_le_bytes());
            out.extend_from_slice(family);
            let text = obj.text.as_bytes();
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
            out.extend_from_slice(text);
            out.extend_from_slice(&obj.raster_origin_x.to_le_bytes());
            out.extend_from_slice(&obj.raster_origin_y.to_le_bytes());
            out.extend_from_slice(&obj.raster.width.to_le_bytes());
            out.extend_from_slice(&obj.raster.height.to_le_bytes());
            for px in &obj.raster.pixels {
                out.extend_from_slice(&px.to_le_bytes());
            }
        }
        let (tag, p1, p2) = adjustment_to_tag(layer.adjustment);
        out.push(tag);
        out.extend_from_slice(&p1.to_le_bytes());
        out.extend_from_slice(&p2.to_le_bytes());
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
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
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
    let v3 = bytes.starts_with(MAGIC);
    let v2 = v3 || bytes.starts_with(MAGIC_V2);
    let mut r = Reader {
        data: body,
        pos: MAGIC.len(), // all magics are the same length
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
    let next_text_id = if v2 { r.u64()?.max(1) } else { 1 };
    let n = pixels_per_layer as usize;
    // Remaining raster-pixel budget shared by text objects, so
    // many objects cannot multiply the allocation cap.
    let mut raster_budget: u64 = MAX_TOTAL_PIXELS;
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
        let mut text_objects = Vec::new();
        if v2 {
            let count = r.u32()?;
            if count > MAX_TEXT_OBJECTS_PER_LAYER {
                return Err(format!("project text object count {count} out of range"));
            }
            for _ in 0..count {
                let id = r.u64()?;
                let (x, y) = (r.f32()?, r.f32()?);
                let size = clamp_text_size(r.f32()?);
                let (bw, bh) = (r.f32()?, r.f32()?);
                if ![x, y, bw, bh].iter().all(|v| v.is_finite())
                    || bw < 0.0
                    || bh < 0.0
                    || bw > 1_000_000.0
                    || bh > 1_000_000.0
                {
                    return Err("project text object geometry out of range".into());
                }
                let bold = r.u8()? != 0;
                let color = r.u32()?;
                let family_len = r.u16()? as usize;
                if family_len > MAX_FAMILY_BYTES {
                    return Err("project text family name too long".into());
                }
                let family = String::from_utf8(r.take(family_len)?.to_vec())
                    .map_err(|_| "project text family is not UTF-8".to_string())?;
                let text_len = r.u32()? as usize;
                // TEXT_MAX_CHARS chars, worst case 4 bytes each.
                if text_len > TEXT_MAX_CHARS * 4 {
                    return Err("project text content too long".into());
                }
                let text = String::from_utf8(r.take(text_len)?.to_vec())
                    .map_err(|_| "project text content is not UTF-8".to_string())?;
                if text.trim().is_empty() {
                    return Err("project text object is blank".into());
                }
                let raster_origin_x = r.i32()?;
                let raster_origin_y = r.i32()?;
                let (rw, rh) = (r.u32()?, r.u32()?);
                let raster_pixels = rw as u64 * rh as u64;
                if rw == 0 || rh == 0 || rw > MAX_DIM || rh > MAX_DIM {
                    return Err("project text raster dimensions out of range".into());
                }
                raster_budget = raster_budget
                    .checked_sub(raster_pixels)
                    .ok_or_else(|| "project text rasters too large to load safely".to_string())?;
                let raw = r.take((raster_pixels * 4) as usize)?;
                let mut rpixels = Vec::with_capacity(raster_pixels as usize);
                for i in 0..raster_pixels as usize {
                    rpixels.push(u32::from_le_bytes(
                        raw[i * 4..i * 4 + 4].try_into().unwrap(),
                    ));
                }
                let raster = Canvas::from_pixels(rw, rh, rpixels)
                    .ok_or_else(|| "project text raster pixel count mismatch".to_string())?;
                text_objects.push(TextObject {
                    id,
                    x,
                    y,
                    text,
                    size,
                    bold,
                    color,
                    family,
                    width: bw,
                    height: bh,
                    raster_origin_x,
                    raster_origin_y,
                    raster,
                });
            }
        }
        let adjustment = if v3 {
            let tag = r.u8()?;
            let (p1, p2) = (r.f32()?, r.f32()?);
            adjustment_from_tag(tag, p1, p2)?
        } else {
            None
        };
        if adjustment.is_some() && !text_objects.is_empty() {
            return Err("project adjustment layer carries text objects".into());
        }
        layers.push(Layer {
            name,
            canvas,
            visible,
            opacity,
            blend,
            mask,
            text_objects,
            adjustment,
        });
    }
    if r.pos != body.len() {
        return Err("project file has trailing garbage".into());
    }
    // Never reuse an id that a loaded object already carries,
    // even if the stored counter was tampered down.
    let max_id = layers
        .iter()
        .flat_map(|l| l.text_objects.iter().map(|o| o.id))
        .max()
        .unwrap_or(0);
    Ok(Document {
        width,
        height,
        active: active.min(layers.len() - 1),
        layers,
        next_text_id: next_text_id.max(max_id + 1).max(1),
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
    #[test]
    fn project_round_trips_editable_text_objects() {
        use crate::text_tool::{entry_from_object, make_text_object, TextEntry};
        let font = crabby_text::load_ui_font().expect("UI font loads");
        let mut doc = Document::new(320, 160, 0xffff_ffff);
        doc.add_layer();
        doc.layers[1].name = "Words".into();
        let mut e = TextEntry::new(24.0, 30.0, 44.0, true, 0xff10_243e);
        e.insert("Editable\ntext");
        e.family = "DejaVu Serif".into();
        let obj = make_text_object(&e, &font, 320, 160).unwrap();
        let id = doc.add_text_object(obj).unwrap();
        let bytes = encode_project(&doc);
        assert!(bytes.starts_with(b"CRABBYPAINT3\n"));
        let back = decode_project(&bytes).unwrap();
        assert_eq!(back.text_object_count(), 1);
        let loaded = back.text_object(1, id).expect("object survives round-trip");
        assert_eq!(loaded.text, "Editable\ntext");
        assert_eq!(loaded.family, "DejaVu Serif");
        assert_eq!((loaded.x, loaded.y, loaded.size), (24.0, 30.0, 44.0));
        assert!(loaded.bold);
        assert_eq!(loaded.color, 0xff10_243e);
        assert_eq!(
            loaded.raster.pixels,
            doc.text_object(1, id).unwrap().raster.pixels
        );
        // Export after reopen matches export before save, and
        // the object is still editable (entry round-trips).
        assert_eq!(back.flatten().pixels, doc.flatten().pixels);
        let reopened = entry_from_object(loaded);
        assert_eq!(reopened.text, "Editable\ntext");
        assert_eq!(reopened.family, "DejaVu Serif");
        // Ids are never reused after a load.
        let mut back = back;
        let obj2 = make_text_object(&e, &font, 320, 160).unwrap();
        let id2 = back.add_text_object(obj2).unwrap();
        assert_ne!(id2, id);
    }

    #[test]
    fn project_v1_files_still_decode_without_text() {
        // Hand-built v1 file: one 2x2 white layer, no text section.
        let mut out = Vec::new();
        out.extend_from_slice(b"CRABBYPAINT1\n");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // active
        out.extend_from_slice(&1u32.to_le_bytes()); // layers
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(b"Bg");
        out.push(1); // visible
        out.extend_from_slice(&1000u16.to_le_bytes()); // opacity
        out.push(0); // blend Normal
        out.push(0); // no mask
        for _ in 0..4 {
            out.extend_from_slice(&0xffff_ffffu32.to_le_bytes());
        }
        let sum = fnv1a(&out);
        out.extend_from_slice(&sum.to_le_bytes());
        assert!(is_project(&out));
        let doc = decode_project(&out).unwrap();
        assert_eq!((doc.width, doc.height, doc.layers.len()), (2, 2, 1));
        assert_eq!(doc.text_object_count(), 0);
        assert!(doc.flatten().pixels.iter().all(|px| *px == 0xffff_ffff));
    }

    #[test]
    fn project_round_trips_adjustment_layers() {
        let mut doc = Document::new(6, 4, 0xffff_0000);
        doc.add_adjustment_layer(Adjustment::HueShift { degrees: 120.0 });
        doc.layers[1].opacity = 0.75;
        doc.layers[1].add_mask(200);
        doc.add_adjustment_layer(Adjustment::BrightnessContrast {
            brightness: 0.08,
            contrast: 1.15,
        });
        doc.add_layer();
        doc.active_canvas_mut().clear(0x0000_0000);
        let bytes = encode_project(&doc);
        assert!(bytes.starts_with(b"CRABBYPAINT3\n"));
        let back = decode_project(&bytes).unwrap();
        assert_eq!(back.layers.len(), 4);
        assert_eq!(
            back.layers[1].adjustment,
            Some(Adjustment::HueShift { degrees: 120.0 })
        );
        assert_eq!(back.layers[1].opacity, 0.75);
        assert!(back.layers[1].has_mask());
        assert_eq!(
            back.layers[2].adjustment,
            Some(Adjustment::BrightnessContrast {
                brightness: 0.08,
                contrast: 1.15,
            })
        );
        assert_eq!(back.layers[3].adjustment, None);
        assert_eq!(back.flatten().pixels, doc.flatten().pixels);
        // Every kind survives the tag mapping.
        for adjustment in [
            Adjustment::Invert,
            Adjustment::Grayscale,
            Adjustment::Sepia,
            Adjustment::Saturation { scale: 1.25 },
        ] {
            let (tag, p1, p2) = adjustment_to_tag(Some(adjustment));
            assert_eq!(adjustment_from_tag(tag, p1, p2).unwrap(), Some(adjustment));
        }
        // Unknown kinds and poisoned parameters are handled
        // honestly: error for the kind, clamp for the params.
        assert!(adjustment_from_tag(99, 0.0, 0.0).is_err());
        assert_eq!(
            adjustment_from_tag(5, f32::NAN, 0.0).unwrap(),
            Some(Adjustment::Saturation { scale: 1.0 })
        );
    }

    #[test]
    fn project_v2_files_still_decode_without_adjustments() {
        // Hand-built v2 file: one 2x2 white layer, zero text
        // objects, no adjustment tail.
        let mut out = Vec::new();
        out.extend_from_slice(b"CRABBYPAINT2\n");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // active
        out.extend_from_slice(&1u32.to_le_bytes()); // layers
        out.extend_from_slice(&1u64.to_le_bytes()); // next text id
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(b"Bg");
        out.push(1); // visible
        out.extend_from_slice(&1000u16.to_le_bytes()); // opacity
        out.push(0); // blend Normal
        out.push(0); // no mask
        for _ in 0..4 {
            out.extend_from_slice(&0xffff_ffffu32.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes()); // text objects
        let sum = fnv1a(&out);
        out.extend_from_slice(&sum.to_le_bytes());
        assert!(is_project(&out));
        let doc = decode_project(&out).unwrap();
        assert_eq!(doc.layers.len(), 1);
        assert_eq!(doc.layers[0].adjustment, None);
        assert!(doc.flatten().pixels.iter().all(|px| *px == 0xffff_ffff));
    }
}
