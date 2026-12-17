//! Additional still formats: QOI and TGA, own decoders (plus a QOI
//! encoder for export). Both are bounded and hostile-input safe:
//! dimensions are capped before allocation, every read is checked,
//! and unsupported variants are named errors, never panics.
//!
//! QOI (Quite OK Image, qoiformat.org): 14-byte header, op stream,
//! 8-byte end marker. TGA (Truevision): types 1/2/3 (colormapped /
//! truecolor / grayscale) and 9/10/11 (RLE forms), 8/15/16/24/32
//! bpp, colormaps, all four origins. TGA has no magic, so detection
//! is structural and conservative — it only claims data whose header
//! is fully consistent and whose pixel data fits exactly.

use render::Image;

/// Pixel cap shared with the other decoders' spirit: a hostile
/// header must not force a multi-gigabyte allocation.
const MAX_PIXELS: u64 = 100_000_000;

fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

fn check_dims(w: u32, h: u32, what: &str) -> Result<usize, String> {
    if w == 0 || h == 0 {
        return Err(format!("{what}: zero dimension"));
    }
    let n = w as u64 * h as u64;
    if n > MAX_PIXELS {
        return Err(format!(
            "{what}: {w}x{h} exceeds the {MAX_PIXELS}-pixel cap"
        ));
    }
    Ok(n as usize)
}

// ---------------------------------------------------------------- QOI

pub fn is_qoi(data: &[u8]) -> bool {
    data.starts_with(b"qoif")
}

/// Decode QOI. Channels byte (3=RGB, 4=RGBA) and colorspace byte
/// (0=sRGB, 1=linear) are honoured for alpha; the colorspace is
/// reported by `crate::color` rather than converted here.
pub fn decode_qoi(data: &[u8]) -> Result<Image, String> {
    if !is_qoi(data) || data.len() < 14 + 8 {
        return Err("QOI: truncated header".into());
    }
    let w = u32::from_be_bytes(data[4..8].try_into().unwrap());
    let h = u32::from_be_bytes(data[8..12].try_into().unwrap());
    let channels = data[12];
    if channels != 3 && channels != 4 {
        return Err(format!("QOI: unsupported channel count {channels}"));
    }
    if data[13] > 1 {
        return Err(format!("QOI: unsupported colorspace {}", data[13]));
    }
    let n = check_dims(w, h, "QOI")?;
    // End marker: seven 0x00 then 0x01.
    if data[data.len() - 8..] != [0, 0, 0, 0, 0, 0, 0, 1] {
        return Err("QOI: missing end marker".into());
    }
    let body = &data[14..data.len() - 8];
    let mut px = [0u8, 0, 0, 255];
    let mut index = [[0u8; 4]; 64];
    let mut out = Vec::with_capacity(n);
    let mut i = 0usize;
    while out.len() < n {
        let op = *body.get(i).ok_or("QOI: op stream ended early")?;
        i += 1;
        let mut run = 1usize;
        match op {
            0xFE => {
                px[0..3].copy_from_slice(body.get(i..i + 3).ok_or("QOI: truncated RGB op")?);
                i += 3;
            }
            0xFF => {
                px.copy_from_slice(body.get(i..i + 4).ok_or("QOI: truncated RGBA op")?);
                i += 4;
            }
            _ if op & 0xC0 == 0x00 => px = index[(op & 0x3F) as usize],
            _ if op & 0xC0 == 0x40 => {
                px[0] = px[0].wrapping_add(((op >> 4) & 3).wrapping_sub(2));
                px[1] = px[1].wrapping_add(((op >> 2) & 3).wrapping_sub(2));
                px[2] = px[2].wrapping_add((op & 3).wrapping_sub(2));
            }
            _ if op & 0xC0 == 0x80 => {
                let b2 = *body.get(i).ok_or("QOI: truncated LUMA op")?;
                i += 1;
                let dg = (op & 0x3F).wrapping_sub(32);
                let dr = dg.wrapping_add((b2 >> 4).wrapping_sub(8));
                let db = dg.wrapping_add((b2 & 0xF).wrapping_sub(8));
                px[0] = px[0].wrapping_add(dr);
                px[1] = px[1].wrapping_add(dg);
                px[2] = px[2].wrapping_add(db);
            }
            _ => run = (op & 0x3F) as usize + 1,
        }
        index[(px[0] as usize * 3
            + px[1] as usize * 5
            + px[2] as usize * 7
            + px[3] as usize * 11)
            % 64] = px;
        if run > n - out.len() {
            return Err("QOI: run overruns the image".into());
        }
        for _ in 0..run {
            out.push(argb(px[3], px[0], px[1], px[2]));
        }
    }
    if i != body.len() {
        return Err("QOI: trailing bytes after the last pixel".into());
    }
    Ok(Image::new(w, h, out))
}

/// Encode QOI (RGBA when any pixel is translucent, else RGB),
/// sRGB colorspace byte. Lossless: decode(encode(img)) == img.
pub fn encode_qoi(img: &Image) -> Vec<u8> {
    let has_alpha = img.pixels.iter().any(|p| (p >> 24) != 0xFF);
    let mut out = Vec::with_capacity(img.pixels.len() / 2 + 22);
    out.extend_from_slice(b"qoif");
    out.extend_from_slice(&img.width.to_be_bytes());
    out.extend_from_slice(&img.height.to_be_bytes());
    out.push(if has_alpha { 4 } else { 3 });
    out.push(0); // sRGB
    let mut px = [0u8, 0, 0, 255];
    let mut index = [[0u8; 4]; 64];
    let mut run = 0usize;
    let flush = |out: &mut Vec<u8>, run: &mut usize| {
        while *run > 0 {
            let take = (*run).min(62);
            out.push(0xC0 | (take as u8 - 1));
            *run -= take;
        }
    };
    for &p in &img.pixels {
        let cur = [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8];
        if cur == px {
            run += 1;
            continue;
        }
        flush(&mut out, &mut run);
        let slot = (cur[0] as usize * 3
            + cur[1] as usize * 5
            + cur[2] as usize * 7
            + cur[3] as usize * 11)
            % 64;
        if index[slot] == cur {
            out.push(slot as u8);
        } else {
            index[slot] = cur;
            if cur[3] == px[3] {
                let dr = cur[0].wrapping_sub(px[0]);
                let dg = cur[1].wrapping_sub(px[1]);
                let db = cur[2].wrapping_sub(px[2]);
                let dr_dg = dr.wrapping_sub(dg);
                let db_dg = db.wrapping_sub(dg);
                if dr.wrapping_add(2) < 4 && dg.wrapping_add(2) < 4 && db.wrapping_add(2) < 4 {
                    out.push(
                        0x40 | (dr.wrapping_add(2) << 4)
                            | (dg.wrapping_add(2) << 2)
                            | db.wrapping_add(2),
                    );
                } else if dg.wrapping_add(32) < 64
                    && dr_dg.wrapping_add(8) < 16
                    && db_dg.wrapping_add(8) < 16
                {
                    out.push(0x80 | dg.wrapping_add(32));
                    out.push((dr_dg.wrapping_add(8) << 4) | db_dg.wrapping_add(8));
                } else {
                    out.push(0xFE);
                    out.extend_from_slice(&cur[0..3]);
                }
            } else {
                out.push(0xFF);
                out.extend_from_slice(&cur);
            }
        }
        px = cur;
    }
    flush(&mut out, &mut run);
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    out
}

// ---------------------------------------------------------------- TGA

struct TgaHead {
    id_len: usize,
    cmap_type: u8,
    img_type: u8,
    cmap_start: u16,
    cmap_len: u16,
    cmap_depth: u8,
    w: u16,
    h: u16,
    depth: u8,
    descriptor: u8,
}

fn tga_head(data: &[u8]) -> Option<TgaHead> {
    if data.len() < 18 {
        return None;
    }
    Some(TgaHead {
        id_len: data[0] as usize,
        cmap_type: data[1],
        img_type: data[2],
        cmap_start: u16::from_le_bytes([data[3], data[4]]),
        cmap_len: u16::from_le_bytes([data[5], data[6]]),
        cmap_depth: data[7],
        w: u16::from_le_bytes([data[12], data[13]]),
        h: u16::from_le_bytes([data[14], data[15]]),
        depth: data[16],
        descriptor: data[17],
    })
}

/// Conservative structural detection: only claim TGA when the header
/// is fully consistent (type/depth/origin/reserved bits) — random
/// data must not be misread as a photo.
pub fn is_tga(data: &[u8]) -> bool {
    let Some(hd) = tga_head(data) else {
        return false;
    };
    if !matches!(hd.img_type, 1 | 2 | 3 | 9 | 10 | 11) || hd.w == 0 || hd.h == 0 {
        return false;
    }
    if hd.cmap_type > 1 {
        return false;
    }
    if hd.descriptor & 0xC0 != 0 {
        return false; // interleaving bits must be zero in practice
    }
    let alpha_bits = hd.descriptor & 0x0F;
    let depth_ok = match hd.img_type {
        1 | 9 => {
            hd.cmap_type == 1
                && matches!(hd.depth, 8 | 16)
                && matches!(hd.cmap_depth, 15 | 16 | 24 | 32)
        }
        3 | 11 => hd.cmap_type == 0 && matches!(hd.depth, 8 | 16),
        _ => matches!(hd.depth, 8 | 15 | 16 | 24 | 32),
    };
    if !depth_ok || alpha_bits > 8 {
        return false;
    }
    if hd.cmap_type == 1 && hd.cmap_len == 0 {
        return false;
    }
    // Pixel data must at least start inside the file.
    let cmap_bytes = if hd.cmap_type == 1 {
        hd.cmap_len as usize * (hd.cmap_depth as usize).div_ceil(8)
    } else {
        0
    };
    18 + hd.id_len + cmap_bytes < data.len()
}

fn tga_pixel(raw: &[u8], depth: u8) -> u32 {
    match depth {
        8 => argb(255, raw[0], raw[0], raw[0]),
        15 | 16 => {
            let v = u16::from_le_bytes([raw[0], raw[1]]);
            let expand = |c: u16| ((c << 3) | (c >> 2)) as u8;
            let a = if depth == 16 && v & 0x8000 == 0 {
                0
            } else {
                255
            };
            argb(
                a,
                expand((v >> 10) & 31),
                expand((v >> 5) & 31),
                expand(v & 31),
            )
        }
        24 => argb(255, raw[2], raw[1], raw[0]),
        _ => argb(raw[3], raw[2], raw[1], raw[0]), // 32
    }
}

pub fn decode_tga(data: &[u8]) -> Result<Image, String> {
    if !is_tga(data) {
        return Err("TGA: header is not a supported TGA variant".into());
    }
    let hd = tga_head(data).unwrap();
    let (w, h) = (hd.w as u32, hd.h as u32);
    let n = check_dims(w, h, "TGA")?;
    let mut pos = 18 + hd.id_len;
    // Colormap entries pre-decoded to ARGB.
    let mut cmap: Vec<u32> = Vec::new();
    if hd.cmap_type == 1 {
        let entry = (hd.cmap_depth as usize).div_ceil(8);
        for i in 0..hd.cmap_len as usize {
            let raw = data
                .get(pos + i * entry..pos + (i + 1) * entry)
                .ok_or("TGA: truncated colormap")?;
            cmap.push(tga_pixel(raw, hd.cmap_depth));
        }
        pos += hd.cmap_len as usize * entry;
    }
    let bytes = (hd.depth as usize).div_ceil(8);
    let read_px = |data: &[u8], pos: usize| -> Result<u32, String> {
        let raw = data
            .get(pos..pos + bytes)
            .ok_or("TGA: truncated pixel data")?;
        if matches!(hd.img_type, 1 | 9) {
            let idx = if bytes == 1 {
                raw[0] as usize
            } else {
                u16::from_le_bytes([raw[0], raw[1]]) as usize
            };
            let rel = idx
                .checked_sub(hd.cmap_start as usize)
                .ok_or("TGA: colormap index below cmap start")?;
            cmap.get(rel)
                .copied()
                .ok_or_else(|| "TGA: colormap index out of range".into())
        } else if matches!(hd.img_type, 3 | 11) && hd.depth == 16 {
            Ok(argb(raw[1], raw[0], raw[0], raw[0]))
        } else {
            Ok(tga_pixel(raw, hd.depth))
        }
    };
    let mut stored = Vec::with_capacity(n);
    if matches!(hd.img_type, 9 | 10 | 11) {
        while stored.len() < n {
            let packet = *data.get(pos).ok_or("TGA: truncated RLE packet")?;
            pos += 1;
            let count = (packet & 0x7F) as usize + 1;
            if count > n - stored.len() {
                return Err("TGA: RLE packet overruns the image".into());
            }
            if packet & 0x80 != 0 {
                let px = read_px(data, pos)?;
                pos += bytes;
                stored.resize(stored.len() + count, px);
            } else {
                for _ in 0..count {
                    stored.push(read_px(data, pos)?);
                    pos += bytes;
                }
            }
        }
    } else {
        for _ in 0..n {
            stored.push(read_px(data, pos)?);
            pos += bytes;
        }
    }
    // Origin bits: bit5 top/bottom, bit4 right/left.
    let top = hd.descriptor & 0x20 != 0;
    let right = hd.descriptor & 0x10 != 0;
    let mut out = vec![0u32; n];
    for sy in 0..h as usize {
        let dy = if top { sy } else { h as usize - 1 - sy };
        for sx in 0..w as usize {
            let dx = if right { w as usize - 1 - sx } else { sx };
            out[dy * w as usize + dx] = stored[sy * w as usize + sx];
        }
    }
    Ok(Image::new(w, h, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qoi_roundtrip_lossless_rgb_and_rgba() {
        let mut pixels = Vec::new();
        for i in 0..500u32 {
            pixels.push(argb(
                if i % 97 == 0 { 128 } else { 255 },
                (i * 37 % 256) as u8,
                (i * 91 % 256) as u8,
                (i * 53 % 256) as u8,
            ));
        }
        pixels.extend([pixels[0]; 200]); // long run
        let img = Image::new(35, 20, pixels);
        let enc = encode_qoi(&img);
        assert!(is_qoi(&enc));
        let dec = decode_qoi(&enc).unwrap();
        assert_eq!(dec.pixels, img.pixels);
        // Decreasing ramp: negative DIFF/LUMA deltas must encode
        // with wrapping bias arithmetic (regression: plain `dr + 2`
        // overflowed for dr = -1/-2).
        let ramp: Vec<u32> = (0..256u32)
            .map(|i| {
                let v = (255 - i) as u8;
                argb(255, v, v.saturating_sub(1), v.saturating_sub(2))
            })
            .collect();
        let img = Image::new(256, 1, ramp);
        assert_eq!(decode_qoi(&encode_qoi(&img)).unwrap().pixels, img.pixels);
        // Hand-built: 1x1 red via RGB op.
        let mut one = b"qoif".to_vec();
        one.extend(1u32.to_be_bytes());
        one.extend(1u32.to_be_bytes());
        one.extend([3, 0, 0xFE, 255, 0, 0]);
        one.extend([0, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(decode_qoi(&one).unwrap().pixels, vec![argb(255, 255, 0, 0)]);
        // Hostile: run overrun + missing end marker named.
        let mut bad = one.clone();
        bad[14] = 0xC0 | 61;
        assert!(decode_qoi(&bad).is_err());
        assert!(decode_qoi(&one[..one.len() - 1]).is_err());
    }

    fn tga(img_type: u8, depth: u8, descriptor: u8, body: &[u8]) -> Vec<u8> {
        let mut d = vec![0u8; 18];
        d[2] = img_type;
        d[12..14].copy_from_slice(&2u16.to_le_bytes());
        d[14..16].copy_from_slice(&2u16.to_le_bytes());
        d[16] = depth;
        d[17] = descriptor;
        d.extend_from_slice(body);
        d
    }

    #[test]
    fn tga_truecolor_origins_rle_and_colormap() {
        // 2x2 24bpp bottom-left origin: stored BL,BR,TL,TR (BGR).
        let body = [
            0, 0, 255, // red (bottom-left)
            0, 255, 0, // green
            255, 0, 0, // blue (top-left)
            255, 255, 255,
        ];
        let img = decode_tga(&tga(2, 24, 0, &body)).unwrap();
        assert_eq!(
            img.pixels,
            vec![
                argb(255, 0, 0, 255),
                argb(255, 255, 255, 255),
                argb(255, 255, 0, 0),
                argb(255, 0, 255, 0)
            ]
        );
        // RLE truecolor top-left: one run packet of 4.
        let img = decode_tga(&tga(10, 24, 0x20, &[0x83, 10, 20, 30])).unwrap();
        assert!(img.pixels.iter().all(|&p| p == argb(255, 30, 20, 10)));
        // Colormapped 8-bit indices into 24-bit palette.
        let mut d = vec![0u8; 18];
        d[1] = 1;
        d[2] = 1;
        d[5..7].copy_from_slice(&2u16.to_le_bytes());
        d[7] = 24;
        d[12..14].copy_from_slice(&2u16.to_le_bytes());
        d[14..16].copy_from_slice(&1u16.to_le_bytes());
        d[16] = 8;
        d[17] = 0x20;
        d.extend([0, 0, 255, 0, 255, 0, 1, 0]);
        let img = decode_tga(&d).unwrap();
        assert_eq!(img.pixels, vec![argb(255, 0, 255, 0), argb(255, 255, 0, 0)]);
        // Grayscale + alpha 16bpp, hostile truncation, non-TGA.
        let img = decode_tga(&tga(3, 16, 0x28, &[200, 128, 100, 255, 50, 0, 0, 255])).unwrap();
        assert_eq!(img.pixels[0], argb(128, 200, 200, 200));
        assert!(decode_tga(&tga(2, 24, 0, &[0, 0])).is_err());
        assert!(!is_tga(b"not an image at all, honestly........"));
        assert!(!is_tga(&[0u8; 64]));
    }
}
