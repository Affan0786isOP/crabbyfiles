//! Minimal PNG writer: 8-bit RGB/RGBA, filter-None rows, stored
//! (uncompressed) DEFLATE blocks inside a zlib stream. Zero
//! dependencies; output is larger than a compressed PNG but valid
//! for every decoder. Used for headless screenshot QA and, in
//! Crabby Paint, for real image export.

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65_521;
        b %= 65_521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(kind);
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

fn encode(raw_rows: &[u8], width: u32, height: u32, color_type: u8) -> Vec<u8> {
    // zlib stream of stored DEFLATE blocks (max 65535 bytes each).
    let mut zlib = vec![0x78, 0x01];
    let mut blocks = raw_rows.chunks(65_535).peekable();
    if blocks.peek().is_none() {
        zlib.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(block) = blocks.next() {
        let last = blocks.peek().is_none();
        zlib.push(if last { 1 } else { 0 });
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(raw_rows).to_be_bytes());

    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, color_type, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

/// Encode an ARGB framebuffer (`0xAARRGGBB` pixels) as an RGB PNG.
pub fn encode_png_argb(pixels: &[u32], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut raw = Vec::with_capacity(h * (1 + w * 3));
    for y in 0..h {
        raw.push(0); // filter: None
        for x in 0..w {
            let px = pixels.get(y * w + x).copied().unwrap_or(0xff00_0000);
            raw.extend_from_slice(&[
                ((px >> 16) & 0xff) as u8,
                ((px >> 8) & 0xff) as u8,
                (px & 0xff) as u8,
            ]);
        }
    }
    encode(&raw, width, height, 2)
}

/// Encode an ARGB pixel buffer as an RGBA PNG (alpha preserved).
pub fn encode_png_rgba(pixels: &[u32], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut raw = Vec::with_capacity(h * (1 + w * 4));
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            let px = pixels.get(y * w + x).copied().unwrap_or(0);
            raw.extend_from_slice(&[
                ((px >> 16) & 0xff) as u8,
                ((px >> 8) & 0xff) as u8,
                (px & 0xff) as u8,
                ((px >> 24) & 0xff) as u8,
            ]);
        }
    }
    encode(&raw, width, height, 6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_structure_and_roundtrip_via_render_decoder() {
        let px = [0xffff_0000, 0xff00_ff00, 0xff00_00ff, 0xff12_3456];
        let png = encode_png_argb(&px, 2, 2);
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
        // The engine's own decoder reads it back pixel-exact.
        let decoded = render::decode_image(&png).expect("decode own png");
        assert_eq!(decoded.pixels, px);
        let png = encode_png_rgba(&px, 2, 2);
        let decoded = render::decode_image(&png).expect("decode rgba png");
        assert_eq!(decoded.pixels, px);
    }
}
