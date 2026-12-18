//! Additional still formats: QOI and TGA (plus a QOI encoder for
//! export), ICO/CUR icons, Netpbm PAM, PFM float maps and
//! farbfeld. All are bounded and hostile-input safe:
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
    // Preflight: the densest op (RUN) yields 62 pixels per
    // body byte, so a header claiming more pixels than the
    // body could ever produce is refused before allocating
    // the output (a 22-byte file once forced a 400 MB
    // with_capacity at the 100 Mpx cap).
    if n > body.len().saturating_mul(62) {
        return Err("QOI: pixel count exceeds what the op stream can produce".into());
    }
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
    // A dims/pixels mismatch (pub fields, debug_assert only in
    // Image::new) would write a header the body cannot honour.
    if img.width == 0
        || img.height == 0
        || img.pixels.len() as u64 != img.width as u64 * img.height as u64
    {
        return Vec::new();
    }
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
    // Preflight against input size before allocating output:
    // uncompressed needs n*bytes; RLE's densest packet is
    // 128 pixels per (1 + bytes) input bytes.
    let remaining = data.len().saturating_sub(pos);
    let plausible = if matches!(hd.img_type, 9 | 10 | 11) {
        n <= remaining.saturating_mul(128) / (1 + bytes)
    } else {
        n.saturating_mul(bytes) <= remaining
    };
    if !plausible {
        return Err("TGA: pixel count exceeds the data present".into());
    }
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

// ---------------------------------------------------------------- ICO/CUR

/// ICO (type 1) / CUR (type 2) container magic.
pub fn is_ico(data: &[u8]) -> bool {
    data.len() >= 6
        && data[0..2] == [0, 0]
        && (data[2..4] == [1, 0] || data[2..4] == [2, 0])
        && u16::from_le_bytes([data[4], data[5]]) > 0
}

/// Largest entry of an ICO/CUR file: PNG-compressed entries go
/// through the render PNG decoder; BMP/DIB entries (1/4/8/24/32
/// bpp, XOR bitmap + AND mask) decode here. CUR hotspots are
/// parsed but not surfaced — a viewer shows the picture.
pub fn decode_ico(data: &[u8]) -> Result<Image, String> {
    if !is_ico(data) {
        return Err("ICO: bad header".into());
    }
    let count = u16::from_le_bytes([data[4], data[5]]) as usize;
    if count > 256 {
        return Err(format!("ICO: implausible entry count {count}"));
    }
    // Pick the largest entry (0 byte = 256), preferring more
    // bits per pixel on ties.
    let mut best: Option<(u32, u16, usize, usize, u32, u32)> = None; // area, bpp, offset, len, w, h
    for i in 0..count {
        let e = 6 + i * 16;
        let entry = data.get(e..e + 16).ok_or("ICO: truncated directory")?;
        let w = if entry[0] == 0 { 256 } else { entry[0] as u32 };
        let h = if entry[1] == 0 { 256 } else { entry[1] as u32 };
        let bpp = u16::from_le_bytes([entry[6], entry[7]]);
        let len = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        if offset.checked_add(len).is_none_or(|end| end > data.len()) || len == 0 {
            continue;
        }
        let cand = (w * h, bpp, offset, len, w, h);
        if best.is_none_or(|b| (cand.0, cand.1) > (b.0, b.1)) {
            best = Some(cand);
        }
    }
    let (_, _, offset, len, entry_w, entry_h) = best.ok_or("ICO: no readable entry")?;
    let entry = &data[offset..offset + len];
    if entry.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        let img = render::decode_image(entry).map_err(|e| format!("ICO PNG entry: {e}"))?;
        // The directory entry is the size contract; a PNG
        // claiming different dimensions is a corrupt icon,
        // not a bigger picture than the entry advertised.
        if img.width != entry_w || img.height != entry_h {
            return Err(format!(
                "ICO: PNG entry is {}x{}, directory says {entry_w}x{entry_h}",
                img.width, img.height
            ));
        }
        return Ok(img);
    }
    decode_ico_dib(entry, entry_w, entry_h)
}

fn decode_ico_dib(d: &[u8], entry_w: u32, entry_h: u32) -> Result<Image, String> {
    if d.len() < 40 {
        return Err("ICO: truncated DIB header".into());
    }
    let header_size = u32::from_le_bytes(d[0..4].try_into().unwrap());
    if header_size < 40 {
        return Err(format!("ICO: unsupported DIB header size {header_size}"));
    }
    let width = i32::from_le_bytes(d[4..8].try_into().unwrap());
    let height2 = i32::from_le_bytes(d[8..12].try_into().unwrap());
    let planes = u16::from_le_bytes([d[12], d[13]]);
    let bpp = u16::from_le_bytes([d[14], d[15]]);
    let compression = u32::from_le_bytes(d[16..20].try_into().unwrap());
    if planes != 1 || compression != 0 {
        return Err(format!(
            "ICO: unsupported planes {planes} / compression {compression}"
        ));
    }
    if width <= 0 || height2 <= 0 || height2 % 2 != 0 {
        return Err("ICO: bad DIB dimensions".into());
    }
    let (w, h) = (width as u32, (height2 / 2) as u32);
    if w != entry_w || h != entry_h {
        return Err(format!(
            "ICO: DIB is {w}x{h}, directory says {entry_w}x{entry_h}"
        ));
    }
    let n = check_dims(w, h, "ICO")?;
    if !matches!(bpp, 1 | 4 | 8 | 24 | 32) {
        return Err(format!("ICO: unsupported bit depth {bpp}"));
    }
    let colors_used = u32::from_le_bytes(d[32..36].try_into().unwrap());
    if bpp <= 8 && colors_used > (1u32 << bpp) {
        return Err(format!(
            "ICO: colors_used {colors_used} exceeds {bpp}bpp palette"
        ));
    }
    let palette_len = if bpp <= 8 {
        if colors_used == 0 {
            1usize << bpp
        } else {
            colors_used as usize
        }
    } else {
        0
    };
    let palette_at = header_size as usize;
    let xor_at = palette_at + palette_len * 4;
    let xor_row = ((w as usize * bpp as usize + 31) / 32) * 4;
    let mask_at = xor_at + xor_row * h as usize;
    let mask_row = ((w as usize + 31) / 32) * 4;
    if d.len() < mask_at {
        return Err("ICO: truncated XOR bitmap".into());
    }
    let palette = |idx: usize| -> u32 {
        let at = palette_at + idx * 4;
        match d.get(at..at + 4) {
            Some(c) => argb(255, c[2], c[1], c[0]),
            None => argb(255, 0, 0, 0),
        }
    };
    let mut out = vec![0u32; n];
    let mut any_alpha = false;
    for y in 0..h {
        // DIB rows are bottom-up.
        let row = xor_at + (h - 1 - y) as usize * xor_row;
        for x in 0..w {
            let px = match bpp {
                32 => {
                    let at = row + x as usize * 4;
                    let c = d.get(at..at + 4).ok_or("ICO: truncated pixels")?;
                    if c[3] != 0 {
                        any_alpha = true;
                    }
                    argb(c[3], c[2], c[1], c[0])
                }
                24 => {
                    let at = row + x as usize * 3;
                    let c = d.get(at..at + 3).ok_or("ICO: truncated pixels")?;
                    argb(255, c[2], c[1], c[0])
                }
                8 => palette(d[row + x as usize] as usize),
                4 => {
                    let byte = d[row + x as usize / 2];
                    palette(if x % 2 == 0 {
                        (byte >> 4) as usize
                    } else {
                        (byte & 0x0f) as usize
                    })
                }
                _ => {
                    let byte = d[row + x as usize / 8];
                    palette(((byte >> (7 - x % 8)) & 1) as usize)
                }
            };
            out[(y * w + x) as usize] = px;
        }
    }
    // Legacy 32bpp icons leave alpha zero everywhere: that
    // means opaque, with the AND mask cutting transparency.
    // (Leap-2 review: mask-only handling left every unmasked
    // pixel transparent too.)
    if bpp == 32 && !any_alpha {
        for px in &mut out {
            *px |= 0xff00_0000;
        }
    }
    // AND mask: 1 = transparent. Applied when present and the
    // XOR bitmap carries no usable alpha of its own.
    if !any_alpha && d.len() >= mask_at + mask_row * h as usize {
        for y in 0..h {
            let row = mask_at + (h - 1 - y) as usize * mask_row;
            for x in 0..w {
                let byte = d[row + x as usize / 8];
                if (byte >> (7 - x % 8)) & 1 == 1 {
                    out[(y * w + x) as usize] &= 0x00ff_ffff;
                }
            }
        }
    }
    Ok(Image::new(w, h, out))
}

// ---------------------------------------------------------------- PAM/PFM

pub fn is_pam(data: &[u8]) -> bool {
    data.starts_with(b"P7\n") || data.starts_with(b"P7\r\n")
}

/// Netpbm PAM (P7): WIDTH/HEIGHT/DEPTH/MAXVAL/TUPLTYPE header,
/// 1-4 channels (gray, gray+alpha, RGB, RGBA), maxval up to
/// 65535 (two-byte big-endian samples above 255).
pub fn decode_pam(data: &[u8]) -> Result<Image, String> {
    if !is_pam(data) {
        return Err("PAM: bad magic".into());
    }
    // Locate ENDHDR in bytes first: the binary body that
    // follows is not UTF-8 and must not poison header parsing.
    let head_len = data[..data.len().min(4096)]
        .windows(6)
        .position(|w| w == b"ENDHDR")
        .map(|at| at + 6)
        .ok_or("PAM: missing ENDHDR")?;
    let text = std::str::from_utf8(&data[..head_len])
        .map_err(|_| "PAM: header is not text".to_string())?;
    let (mut w, mut h, mut depth, mut maxval) = (0u32, 0u32, 0u32, 0u32);
    let mut tupl = String::new();
    let mut seen: Vec<&str> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line == "ENDHDR" {
            break;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (key, value) = (parts.next(), parts.next());
        if let Some(key) = key {
            if matches!(key, "WIDTH" | "HEIGHT" | "DEPTH" | "MAXVAL" | "TUPLTYPE") {
                if seen.contains(&key) {
                    return Err(format!("PAM: duplicate {key}"));
                }
                seen.push(key);
            }
        }
        match (key, value) {
            (Some("WIDTH"), Some(v)) => w = v.parse().map_err(|_| "PAM: bad WIDTH")?,
            (Some("HEIGHT"), Some(v)) => h = v.parse().map_err(|_| "PAM: bad HEIGHT")?,
            (Some("DEPTH"), Some(v)) => depth = v.parse().map_err(|_| "PAM: bad DEPTH")?,
            (Some("MAXVAL"), Some(v)) => maxval = v.parse().map_err(|_| "PAM: bad MAXVAL")?,
            (Some("TUPLTYPE"), Some(v)) => tupl = v.to_string(),
            _ => {}
        }
    }
    // Body starts after ENDHDR's line ending (LF or CRLF;
    // counting line lengths undercounts CRLF headers and
    // shifts the binary body — Leap-2 review).
    let mut body_at = head_len;
    if data.get(body_at) == Some(&b'\r') {
        body_at += 1;
    }
    if data.get(body_at) == Some(&b'\n') {
        body_at += 1;
    }
    if !(1..=4).contains(&depth) || maxval == 0 || maxval > 65535 {
        return Err(format!("PAM: unsupported DEPTH {depth} / MAXVAL {maxval}"));
    }
    // TUPLTYPE, when present, must agree with DEPTH: a
    // DEPTH 3 / TUPLTYPE GRAYSCALE file decoded as RGB is a
    // silent mis-decode, not a tolerant read.
    if !tupl.is_empty() {
        let want = match tupl.as_str() {
            "BLACKANDWHITE" | "GRAYSCALE" => 1,
            "BLACKANDWHITE_ALPHA" | "GRAYSCALE_ALPHA" => 2,
            "RGB" => 3,
            "RGB_ALPHA" => 4,
            _ => return Err(format!("PAM: unknown TUPLTYPE {tupl}")),
        };
        if want != depth {
            return Err(format!("PAM: TUPLTYPE {tupl} disagrees with DEPTH {depth}"));
        }
    }
    let n = check_dims(w, h, "PAM")?;
    let bytes_per = if maxval > 255 { 2 } else { 1 };
    let need = n * depth as usize * bytes_per;
    let body = data.get(body_at..).ok_or("PAM: truncated body")?;
    if body.len() < need {
        return Err("PAM: truncated body".into());
    }
    if body.len() > need {
        return Err("PAM: trailing bytes after body".into());
    }
    let sample = |i: usize| -> u8 {
        let v = if bytes_per == 2 {
            u16::from_be_bytes([body[i * 2], body[i * 2 + 1]]) as u32
        } else {
            body[i] as u32
        };
        ((v * 255 + maxval / 2) / maxval).min(255) as u8
    };
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let base = i * depth as usize;
        let px = match depth {
            1 => {
                let g = sample(base);
                argb(255, g, g, g)
            }
            2 => {
                let g = sample(base);
                argb(sample(base + 1), g, g, g)
            }
            3 => argb(255, sample(base), sample(base + 1), sample(base + 2)),
            _ => argb(
                sample(base + 3),
                sample(base),
                sample(base + 1),
                sample(base + 2),
            ),
        };
        out.push(px);
    }
    Ok(Image::new(w, h, out))
}

pub fn is_pfm(data: &[u8]) -> bool {
    data.starts_with(b"PF\n")
        || data.starts_with(b"Pf\n")
        || data.starts_with(b"PF\r")
        || data.starts_with(b"Pf\r")
}

/// Portable FloatMap: PF (RGB) / Pf (gray) float32 samples,
/// bottom-up rows, scale sign selects endianness. Values are
/// clamped to 0..=1 for display (no tone mapping claimed).
pub fn decode_pfm(data: &[u8]) -> Result<Image, String> {
    if !is_pfm(data) {
        return Err("PFM: bad magic".into());
    }
    let color = data[1] == b'F';
    // Three whitespace-separated header tokens after the magic;
    // '#' comments may appear between them.
    let mut pos = 2usize;
    let mut tokens: Vec<String> = Vec::new();
    while tokens.len() < 3 {
        while pos < data.len() && data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos < data.len() && data[pos] == b'#' {
            while pos < data.len() && data[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        let start = pos;
        while pos < data.len() && !data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if start == pos {
            return Err("PFM: truncated header".into());
        }
        tokens.push(String::from_utf8_lossy(&data[start..pos]).into_owned());
    }
    // One whitespace byte separates header from binary body;
    // a CRLF pair is that one separator (Leap-2 review).
    if data.get(pos) == Some(&b'\r') && data.get(pos + 1) == Some(&b'\n') {
        pos += 2;
    } else {
        pos += 1;
    }
    let w: u32 = tokens[0].parse().map_err(|_| "PFM: bad width")?;
    let h: u32 = tokens[1].parse().map_err(|_| "PFM: bad height")?;
    let scale: f32 = tokens[2].parse().map_err(|_| "PFM: bad scale")?;
    if scale == 0.0 || !scale.is_finite() {
        return Err("PFM: bad scale".into());
    }
    let n = check_dims(w, h, "PFM")?;
    let channels = if color { 3 } else { 1 };
    let body = data.get(pos..).ok_or("PFM: truncated body")?;
    if body.len() < n * channels * 4 {
        return Err("PFM: truncated body".into());
    }
    if body.len() > n * channels * 4 {
        return Err("PFM: trailing bytes after body".into());
    }
    let little = scale < 0.0;
    let gain = scale.abs();
    let sample = |i: usize| -> u8 {
        let bytes: [u8; 4] = body[i * 4..i * 4 + 4].try_into().unwrap();
        let v = if little {
            f32::from_le_bytes(bytes)
        } else {
            f32::from_be_bytes(bytes)
        } * gain;
        if v.is_finite() {
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        } else {
            0
        }
    };
    let mut out = vec![0u32; n];
    for y in 0..h {
        let src_y = h - 1 - y; // PFM rows are bottom-up
        for x in 0..w {
            let base = (src_y as usize * w as usize + x as usize) * channels;
            out[(y * w + x) as usize] = if color {
                argb(255, sample(base), sample(base + 1), sample(base + 2))
            } else {
                let g = sample(base);
                argb(255, g, g, g)
            };
        }
    }
    Ok(Image::new(w, h, out))
}

// ---------------------------------------------------------------- farbfeld

pub fn is_farbfeld(data: &[u8]) -> bool {
    data.starts_with(b"farbfeld")
}

/// farbfeld (suckless): magic + BE u32 dims + RGBA u16 BE
/// samples, shown at 8 bits per channel (high byte).
pub fn decode_farbfeld(data: &[u8]) -> Result<Image, String> {
    if !is_farbfeld(data) || data.len() < 16 {
        return Err("farbfeld: truncated header".into());
    }
    let w = u32::from_be_bytes(data[8..12].try_into().unwrap());
    let h = u32::from_be_bytes(data[12..16].try_into().unwrap());
    let n = check_dims(w, h, "farbfeld")?;
    let body = &data[16..];
    if body.len() < n * 8 {
        return Err("farbfeld: truncated body".into());
    }
    if body.len() > n * 8 {
        return Err("farbfeld: trailing bytes after body".into());
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let c = &body[i * 8..i * 8 + 8];
        out.push(argb(c[6], c[0], c[2], c[4]));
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
    #[test]
    fn ico_dib_and_mask() {
        // 2x2 32bpp DIB entry, bottom-up, one masked pixel.
        let mut dib = Vec::new();
        dib.extend(40u32.to_le_bytes());
        dib.extend(2i32.to_le_bytes());
        dib.extend(4i32.to_le_bytes()); // height * 2
        dib.extend(1u16.to_le_bytes());
        dib.extend(32u16.to_le_bytes());
        dib.extend(0u32.to_le_bytes());
        dib.extend([0u8; 20]);
        // bottom row (blue, white), top row (red, green) BGRA
        dib.extend([255, 0, 0, 255, 255, 255, 255, 255]);
        dib.extend([0, 0, 255, 255, 0, 255, 0, 255]);
        // AND mask rows (bottom, top): mask top-right pixel.
        dib.extend([0, 0, 0, 0, 0b0100_0000, 0, 0, 0]);
        let mut ico = vec![0, 0, 1, 0, 1, 0];
        ico.extend([2, 2, 0, 0]);
        ico.extend(1u16.to_le_bytes());
        ico.extend(32u16.to_le_bytes());
        ico.extend((dib.len() as u32).to_le_bytes());
        ico.extend(22u32.to_le_bytes());
        ico.extend(&dib);
        assert!(is_ico(&ico));
        let img = decode_ico(&ico).unwrap();
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(img.pixels[0], argb(255, 255, 0, 0));
        assert_eq!(img.pixels[1] >> 24, 255, "real alpha wins over mask");
        assert_eq!(img.pixels[2], argb(255, 0, 0, 255));
        // Legacy zero-alpha 32bpp + AND mask: unmasked pixels
        // are opaque, masked ones transparent (Leap-2 review).
        let mut dib0 = dib.clone();
        for i in 0..4 {
            dib0[40 + i * 4 + 3] = 0;
        }
        let mut ico0 = ico[..22].to_vec();
        ico0.extend(&dib0);
        let img0 = decode_ico(&ico0).unwrap();
        assert_eq!(img0.pixels[0], argb(255, 255, 0, 0), "unmasked opaque");
        assert_eq!(img0.pixels[1] >> 24, 0, "masked transparent");
        assert!(decode_ico(&ico[..10]).is_err());
        assert!(!is_ico(b"not an icon........"));
    }

    #[test]
    fn pam_pfm_farbfeld() {
        let mut pam =
            b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n".to_vec();
        pam.extend([255, 0, 0, 128, 0, 255, 0, 255]);
        let img = decode_pam(&pam).unwrap();
        assert_eq!(img.pixels, vec![argb(128, 255, 0, 0), argb(255, 0, 255, 0)]);
        // 16-bit gray PAM scales down.
        let mut pam16 = b"P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 65535\nENDHDR\n".to_vec();
        pam16.extend([0x80, 0x00]);
        assert_eq!(
            decode_pam(&pam16).unwrap().pixels[0],
            argb(255, 128, 128, 128)
        );
        assert!(decode_pam(b"P7\nWIDTH 2\nENDHDR\n").is_err());
        // CRLF header: body must not shift (Leap-2 review).
        let mut pam_crlf =
            b"P7\r\nWIDTH 2\r\nHEIGHT 1\r\nDEPTH 4\r\nMAXVAL 255\r\nENDHDR\r\n".to_vec();
        pam_crlf.extend([255, 0, 0, 128, 0, 255, 0, 255]);
        assert_eq!(
            decode_pam(&pam_crlf).unwrap().pixels,
            vec![argb(128, 255, 0, 0), argb(255, 0, 255, 0)]
        );

        // PFM gray, little-endian, bottom-up: stored [0.0, 1.0]
        // for a 1x2 image means top row is white.
        let mut pfm = b"Pf\n1 2\n-1.0\n".to_vec();
        pfm.extend(0.0f32.to_le_bytes());
        pfm.extend(1.0f32.to_le_bytes());
        let img = decode_pfm(&pfm).unwrap();
        assert_eq!(
            img.pixels,
            vec![argb(255, 255, 255, 255), argb(255, 0, 0, 0)]
        );
        // CRLF header separator (Leap-2 review).
        let mut pfm_crlf = b"Pf\r\n1 2\r\n-1.0\r\n".to_vec();
        pfm_crlf.extend(0.0f32.to_le_bytes());
        pfm_crlf.extend(1.0f32.to_le_bytes());
        assert_eq!(decode_pfm(&pfm_crlf).unwrap().pixels, img.pixels);
        assert!(decode_pfm(b"Pf\n9 9\n-1.0\nshort").is_err());

        let mut ff = b"farbfeld".to_vec();
        ff.extend(1u32.to_be_bytes());
        ff.extend(1u32.to_be_bytes());
        ff.extend([0xff, 0xff, 0x80, 0x00, 0x00, 0x00, 0x40, 0x00]);
        assert_eq!(
            decode_farbfeld(&ff).unwrap().pixels[0],
            argb(0x40, 0xff, 0x80, 0x00)
        );
        assert!(decode_farbfeld(&ff[..20]).is_err());
    }

    #[test]
    fn hostile_headers_preflight_and_structural_checks() {
        // QOI header claiming 100 Mpx over a 1-byte body must
        // refuse before allocating the output.
        let mut qoi = b"qoif".to_vec();
        qoi.extend(10_000u32.to_be_bytes());
        qoi.extend(10_000u32.to_be_bytes());
        qoi.extend([3, 0, 0xC0]);
        qoi.extend([0, 0, 0, 0, 0, 0, 0, 1]);
        assert!(decode_qoi(&qoi).unwrap_err().contains("op stream"));
        // TGA claiming 2x2 with one pixel of data.
        assert!(decode_tga(&tga(2, 24, 0x20, &[0, 0, 0])).is_err());
        // PAM TUPLTYPE/DEPTH disagreement, duplicate key, and
        // trailing bytes are named errors, not mis-decodes.
        let mut pam =
            b"P7\nWIDTH 1\nHEIGHT 1\nDEPTH 3\nMAXVAL 255\nTUPLTYPE GRAYSCALE\nENDHDR\n".to_vec();
        pam.extend([1, 2, 3]);
        assert!(decode_pam(&pam).unwrap_err().contains("TUPLTYPE"));
        let mut pam2 = b"P7\nWIDTH 1\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 255\nENDHDR\n".to_vec();
        pam2.extend([7]);
        assert!(decode_pam(&pam2).unwrap_err().contains("duplicate"));
        let mut pam3 = b"P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 255\nENDHDR\n".to_vec();
        pam3.extend([7, 8]);
        assert!(decode_pam(&pam3).unwrap_err().contains("trailing"));
        // farbfeld/PFM trailing bytes likewise.
        let mut ff = b"farbfeld".to_vec();
        ff.extend(1u32.to_be_bytes());
        ff.extend(1u32.to_be_bytes());
        ff.extend([0xff; 9]);
        assert!(decode_farbfeld(&ff).is_err());
    }
}
