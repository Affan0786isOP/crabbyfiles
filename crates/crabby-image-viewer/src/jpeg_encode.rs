//! Baseline JPEG encoding (ITU T.81 / JFIF 1.1), written from the
//! spec in pure Rust, std only — no new dependencies.
//!
//! What is implemented, honestly:
//! - Sequential DCT-based baseline process (SOF0), 8-bit samples,
//!   Huffman entropy coding with the standard Annex K luminance /
//!   chrominance quantization and Huffman tables.
//! - JFIF APP0 header, RGB -> YCbCr (JFIF coefficients), level
//!   shift, float separable 8x8 FDCT, quality scaling of the quant
//!   tables in the usual libjpeg style (quality 1..=100).
//! - Chroma subsampling selectable: 4:2:0 (default, 2x2 box-average
//!   chroma, edge-replicated) or 4:4:4 (no subsampling).
//! - Optional restart markers (DRI + RSTn, DC predictors reset).
//! - Alpha is flattened onto white before encoding (JPEG has no
//!   alpha channel); fully transparent pixels export as white.
//! - Odd dimensions are handled by edge replication into whole
//!   MCUs; the SOF carries the true dimensions.
//!
//! Not claimed: progressive / arithmetic / lossless JPEG, 12-bit
//! samples, CMYK/Adobe APP14, EXIF embedding, optimized (per-image)
//! Huffman tables, or trellis quantization. Images with a zero
//! dimension, or a dimension above 65535 (the SOF field width),
//! encode to an empty `Vec` rather than a corrupt file.

use render::Image;

/// Default export quality (libjpeg-style 1..=100 scale).
pub const DEFAULT_JPEG_QUALITY: u8 = 90;

/// Chroma subsampling for the encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JpegSubsampling {
    /// No subsampling: one Y, Cb and Cr block per MCU.
    S444,
    /// 2x2 chroma subsampling: four Y blocks + one Cb + one Cr
    /// per MCU. The usual photo-export choice.
    S420,
}

/// Encoder options. `quality` is clamped to 1..=100;
/// `restart_interval` is in MCUs, 0 disables restart markers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JpegOptions {
    pub quality: u8,
    pub subsampling: JpegSubsampling,
    pub restart_interval: u16,
}

impl Default for JpegOptions {
    fn default() -> Self {
        JpegOptions {
            quality: DEFAULT_JPEG_QUALITY,
            subsampling: JpegSubsampling::S420,
            restart_interval: 0,
        }
    }
}

/// Encode with default options (4:2:0, no restart markers) at the
/// given quality (clamped to 1..=100).
pub fn encode_jpeg(img: &Image, quality: u8) -> Vec<u8> {
    encode_jpeg_with_options(
        img,
        JpegOptions {
            quality,
            ..JpegOptions::default()
        },
    )
}

/// Encode with explicit options. See the module docs for the
/// alpha-flattening and empty/oversize behaviour.
pub fn encode_jpeg_with_options(img: &Image, opts: JpegOptions) -> Vec<u8> {
    let (w, h) = (img.width, img.height);
    if w == 0
        || h == 0
        || w > 0xffff
        || h > 0xffff
        || img.pixels.len() as u64 != w as u64 * h as u64
    {
        // Empty/oversize/mismatched (pub fields) encode to an
        // empty Vec rather than panicking in gather_block or
        // writing a corrupt file.
        return Vec::new();
    }
    let quality = opts.quality.clamp(1, 100);
    let q_luma = scaled_quant(&QUANT_LUMA, quality);
    let q_chroma = scaled_quant(&QUANT_CHROMA, quality);
    let huff = HuffTables::standard();

    let mut out = Vec::with_capacity(1024 + (w as usize * h as usize) / 4);
    // SOI.
    out.extend_from_slice(&[0xff, 0xd8]);
    // APP0 JFIF 1.1, density 1x1 (aspect only), no thumbnail.
    segment(&mut out, 0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    // DQT: table 0 = luma, table 1 = chroma, values in zigzag order.
    let mut dqt = Vec::with_capacity(2 * 65);
    for (id, table) in [(0u8, &q_luma), (1u8, &q_chroma)] {
        dqt.push(id); // Pq=0 (8-bit), Tq=id
        for &zi in &ZIGZAG {
            dqt.push(table[zi]);
        }
    }
    segment(&mut out, 0xdb, &dqt);
    // SOF0: 8-bit, 3 components (Y=1, Cb=2, Cr=3).
    let y_sampling = match opts.subsampling {
        JpegSubsampling::S444 => 0x11,
        JpegSubsampling::S420 => 0x22,
    };
    let mut sof = Vec::with_capacity(15);
    sof.push(8); // sample precision
    sof.extend_from_slice(&(h as u16).to_be_bytes());
    sof.extend_from_slice(&(w as u16).to_be_bytes());
    sof.push(3); // components
    sof.extend_from_slice(&[1, y_sampling, 0]); // Y, quant table 0
    sof.extend_from_slice(&[2, 0x11, 1]); // Cb, quant table 1
    sof.extend_from_slice(&[3, 0x11, 1]); // Cr, quant table 1
    segment(&mut out, 0xc0, &sof);
    // DHT: DC luma (class 0 id 0), AC luma (1/0), DC chroma (0/1),
    // AC chroma (1/1) — the standard Annex K tables.
    let mut dht = Vec::new();
    for (class_id, bits, vals) in [
        (0x00u8, &DC_LUMA_BITS, &DC_LUMA_VALS[..]),
        (0x10, &AC_LUMA_BITS, &AC_LUMA_VALS[..]),
        (0x01, &DC_CHROMA_BITS, &DC_CHROMA_VALS[..]),
        (0x11, &AC_CHROMA_BITS, &AC_CHROMA_VALS[..]),
    ] {
        dht.push(class_id);
        dht.extend_from_slice(bits);
        dht.extend_from_slice(vals);
    }
    segment(&mut out, 0xc4, &dht);
    // DRI, only when restart markers are requested.
    if opts.restart_interval > 0 {
        segment(&mut out, 0xdd, &opts.restart_interval.to_be_bytes());
    }
    // SOS: Y uses Huffman tables 0/0, Cb/Cr use 1/1; Ss=0, Se=63,
    // Ah=Al=0 (baseline spectral selection).
    segment(&mut out, 0xda, &[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    // Entropy-coded scan.
    let mut bw = BitWriter::new(&mut out);
    let mut dc_pred = [0i32; 3];
    let (mcu_w, mcu_h) = match opts.subsampling {
        JpegSubsampling::S444 => (8u32, 8u32),
        JpegSubsampling::S420 => (16u32, 16u32),
    };
    let mcus_x = w.div_ceil(mcu_w);
    let mcus_y = h.div_ceil(mcu_h);
    let mut mcu_index: u32 = 0;
    let mut rst_next: u8 = 0;
    for my in 0..mcus_y {
        for mx in 0..mcus_x {
            if opts.restart_interval > 0
                && mcu_index > 0
                && mcu_index % opts.restart_interval as u32 == 0
            {
                bw.restart(rst_next);
                rst_next = (rst_next + 1) % 8;
                dc_pred = [0; 3];
            }
            mcu_index += 1;
            match opts.subsampling {
                JpegSubsampling::S444 => {
                    for comp in 0..3 {
                        let block = gather_block(img, mx * 8, my * 8, comp, 1);
                        encode_block(
                            &mut bw,
                            &block,
                            if comp == 0 { &q_luma } else { &q_chroma },
                            if comp == 0 {
                                &huff.dc_luma
                            } else {
                                &huff.dc_chroma
                            },
                            if comp == 0 {
                                &huff.ac_luma
                            } else {
                                &huff.ac_chroma
                            },
                            &mut dc_pred[comp],
                        );
                    }
                }
                JpegSubsampling::S420 => {
                    // Four luma blocks in raster order inside the MCU.
                    for by in 0..2 {
                        for bx in 0..2 {
                            let block = gather_block(img, mx * 16 + bx * 8, my * 16 + by * 8, 0, 1);
                            encode_block(
                                &mut bw,
                                &block,
                                &q_luma,
                                &huff.dc_luma,
                                &huff.ac_luma,
                                &mut dc_pred[0],
                            );
                        }
                    }
                    for comp in 1..3 {
                        let block = gather_block(img, mx * 16, my * 16, comp, 2);
                        encode_block(
                            &mut bw,
                            &block,
                            &q_chroma,
                            &huff.dc_chroma,
                            &huff.ac_chroma,
                            &mut dc_pred[comp],
                        );
                    }
                }
            }
        }
    }
    bw.finish();
    // EOI.
    out.extend_from_slice(&[0xff, 0xd9]);
    out
}

/// Write a length-prefixed marker segment (length includes itself).
fn segment(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    out.extend_from_slice(&[0xff, marker]);
    out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(payload);
}

/// One ARGB pixel flattened onto white, returned as (R, G, B).
fn flattened_rgb(px: u32) -> (f32, f32, f32) {
    let a = ((px >> 24) & 0xff) as f32;
    let inv = 255.0 - a;
    let chan = |shift: u32| (((px >> shift) & 0xff) as f32 * a + 255.0 * inv) / 255.0;
    (chan(16), chan(8), chan(0))
}

/// JFIF YCbCr for one pixel, component `comp` (0=Y, 1=Cb, 2=Cr),
/// rounded and clamped to 0..=255.
fn component(px: u32, comp: usize) -> f32 {
    let (r, g, b) = flattened_rgb(px);
    let v = match comp {
        0 => 0.299 * r + 0.587 * g + 0.114 * b,
        1 => -0.168_735_89 * r - 0.331_264_11 * g + 0.5 * b + 128.0,
        _ => 0.5 * r - 0.418_687_59 * g - 0.081_312_41 * b + 128.0,
    };
    v.round().clamp(0.0, 255.0)
}

/// Gather an 8x8 level-shifted block for `comp` whose top-left
/// sample sits at (`ox`, `oy`) in image coordinates. With
/// `step == 2` (4:2:0 chroma) each sample box-averages the 2x2
/// pixel neighbourhood. Coordinates are edge-clamped (replicated)
/// so odd dimensions need no special casing.
fn gather_block(img: &Image, ox: u32, oy: u32, comp: usize, step: u32) -> [f32; 64] {
    let mut block = [0f32; 64];
    for by in 0..8u32 {
        for bx in 0..8u32 {
            let mut sum = 0.0f32;
            for dy in 0..step {
                for dx in 0..step {
                    let x = (ox + bx * step + dx).min(img.width - 1);
                    let y = (oy + by * step + dy).min(img.height - 1);
                    sum += component(img.pixel(x, y), comp);
                }
            }
            block[(by * 8 + bx) as usize] = sum / (step * step) as f32 - 128.0;
        }
    }
    block
}

/// Quantize one block and entropy-code it: FDCT, divide by the
/// quant table (round to nearest), zigzag, DC difference + AC
/// run/size Huffman coding.
fn encode_block(
    bw: &mut BitWriter,
    block: &[f32; 64],
    quant: &[u8; 64],
    dc_table: &HuffEnc,
    ac_table: &HuffEnc,
    dc_pred: &mut i32,
) {
    let coeffs = fdct(block);
    let mut zz = [0i32; 64];
    for (i, &zi) in ZIGZAG.iter().enumerate() {
        zz[i] = (coeffs[zi] / quant[zi] as f32).round() as i32;
    }
    // DC: category of the difference, then the difference bits
    // (one's-complement form for negatives, per T.81 F.1.2.1).
    let diff = zz[0] - *dc_pred;
    *dc_pred = zz[0];
    let cat = magnitude_category(diff);
    bw.write_code(dc_table, cat);
    if cat > 0 {
        bw.write_bits(amplitude_bits(diff, cat), cat);
    }
    // AC: run/size symbols, ZRL for 16-zero runs, EOB to finish.
    let mut run = 0usize;
    for &coef in &zz[1..] {
        if coef == 0 {
            run += 1;
            continue;
        }
        while run >= 16 {
            bw.write_code(ac_table, 0xf0); // ZRL
            run -= 16;
        }
        let size = magnitude_category(coef);
        bw.write_code(ac_table, ((run as u8) << 4) | size);
        bw.write_bits(amplitude_bits(coef, size), size);
        run = 0;
    }
    if run > 0 {
        bw.write_code(ac_table, 0x00); // EOB
    }
}

/// Number of bits needed for |v| (JPEG SSSS category); 0 for zero.
fn magnitude_category(v: i32) -> u8 {
    let mut n = v.unsigned_abs();
    let mut cat = 0u8;
    while n > 0 {
        cat += 1;
        n >>= 1;
    }
    cat
}

/// The `cat`-bit amplitude encoding: v itself when positive,
/// v - 1 (one's complement within `cat` bits) when negative.
fn amplitude_bits(v: i32, cat: u8) -> u32 {
    if v >= 0 {
        v as u32
    } else {
        (v - 1) as u32 & ((1u32 << cat) - 1)
    }
}

/// Separable float FDCT (T.81 F.12 definition):
/// F(u,v) = (Cu Cv / 4) * sum over x,y of f(x,y)
///          cos((2x+1) u pi / 16) cos((2y+1) v pi / 16).
fn fdct(block: &[f32; 64]) -> [f32; 64] {
    // cos_table[u][x] = cos((2x+1) * u * pi / 16)
    let mut cos_table = [[0f32; 8]; 8];
    for (u, row) in cos_table.iter_mut().enumerate() {
        for (x, c) in row.iter_mut().enumerate() {
            *c = (((2 * x + 1) * u) as f32 * std::f32::consts::PI / 16.0).cos();
        }
    }
    // Rows first: tmp[y][u] = sum_x block[y][x] * cos(u, x).
    let mut tmp = [0f32; 64];
    for y in 0..8 {
        for u in 0..8 {
            let mut sum = 0.0f32;
            for x in 0..8 {
                sum += block[y * 8 + x] * cos_table[u][x];
            }
            tmp[y * 8 + u] = sum;
        }
    }
    // Then columns, with the Cu Cv / 4 normalization.
    let c = |i: usize| {
        if i == 0 {
            std::f32::consts::FRAC_1_SQRT_2
        } else {
            1.0
        }
    };
    let mut out = [0f32; 64];
    for v in 0..8 {
        for u in 0..8 {
            let mut sum = 0.0f32;
            for y in 0..8 {
                sum += tmp[y * 8 + u] * cos_table[v][y];
            }
            out[v * 8 + u] = sum * c(u) * c(v) / 4.0;
        }
    }
    out
}

/// libjpeg-style quality scaling of a base quant table.
fn scaled_quant(base: &[u8; 64], quality: u8) -> [u8; 64] {
    let q = quality.clamp(1, 100) as u32;
    let scale = if q < 50 { 5000 / q } else { 200 - q * 2 };
    let mut out = [0u8; 64];
    for (o, &b) in out.iter_mut().zip(base.iter()) {
        *o = ((b as u32 * scale + 50) / 100).clamp(1, 255) as u8;
    }
    out
}

/// MSB-first bit writer with 0xFF byte stuffing (T.81 F.1.2.3):
/// every entropy-coded 0xFF byte is followed by a stuffed 0x00 so
/// it can never be mistaken for a marker.
struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    acc: u32,
    nbits: u32,
}

impl<'a> BitWriter<'a> {
    fn new(out: &'a mut Vec<u8>) -> Self {
        BitWriter {
            out,
            acc: 0,
            nbits: 0,
        }
    }

    fn write_bits(&mut self, value: u32, len: u8) {
        if len == 0 {
            return;
        }
        self.acc = (self.acc << len) | (value & ((1u32 << len) - 1));
        self.nbits += len as u32;
        while self.nbits >= 8 {
            let byte = (self.acc >> (self.nbits - 8)) as u8;
            self.out.push(byte);
            if byte == 0xff {
                self.out.push(0x00);
            }
            self.nbits -= 8;
            self.acc &= (1u32 << self.nbits) - 1;
        }
    }

    fn write_code(&mut self, table: &HuffEnc, symbol: u8) {
        let (code, len) = table.codes[symbol as usize];
        debug_assert!(len > 0, "symbol {symbol:#x} not in Huffman table");
        self.write_bits(code, len);
    }

    /// Pad the partial byte with 1 bits (T.81 F.1.2.3).
    fn align(&mut self) {
        if self.nbits > 0 {
            let pad = 8 - self.nbits;
            self.write_bits((1u32 << pad) - 1, pad as u8);
        }
    }

    /// End a restart interval: align, then emit RSTn (no stuffing
    /// after a real marker).
    fn restart(&mut self, n: u8) {
        self.align();
        self.out.extend_from_slice(&[0xff, 0xd0 + n]);
    }

    fn finish(&mut self) {
        self.align();
    }
}

/// Canonical Huffman encode table built from a BITS/values pair.
struct HuffEnc {
    /// (code, length) per symbol; length 0 = symbol not present.
    codes: [(u32, u8); 256],
}

impl HuffEnc {
    fn from_bits_vals(bits: &[u8; 16], vals: &[u8]) -> HuffEnc {
        let mut codes = [(0u32, 0u8); 256];
        let mut code: u32 = 0;
        let mut idx = 0usize;
        for (len_idx, &count) in bits.iter().enumerate() {
            for _ in 0..count {
                codes[vals[idx] as usize] = (code, (len_idx + 1) as u8);
                idx += 1;
                code += 1;
            }
            code <<= 1;
        }
        debug_assert_eq!(idx, vals.len());
        HuffEnc { codes }
    }
}

struct HuffTables {
    dc_luma: HuffEnc,
    ac_luma: HuffEnc,
    dc_chroma: HuffEnc,
    ac_chroma: HuffEnc,
}

impl HuffTables {
    fn standard() -> HuffTables {
        HuffTables {
            dc_luma: HuffEnc::from_bits_vals(&DC_LUMA_BITS, &DC_LUMA_VALS),
            ac_luma: HuffEnc::from_bits_vals(&AC_LUMA_BITS, &AC_LUMA_VALS),
            dc_chroma: HuffEnc::from_bits_vals(&DC_CHROMA_BITS, &DC_CHROMA_VALS),
            ac_chroma: HuffEnc::from_bits_vals(&AC_CHROMA_BITS, &AC_CHROMA_VALS),
        }
    }
}

/// Zigzag scan order: ZIGZAG[i] is the raster index of the i-th
/// coefficient in zigzag order.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, //
    17, 24, 32, 25, 18, 11, 4, 5, //
    12, 19, 26, 33, 40, 48, 41, 34, //
    27, 20, 13, 6, 7, 14, 21, 28, //
    35, 42, 49, 56, 57, 50, 43, 36, //
    29, 22, 15, 23, 30, 37, 44, 51, //
    58, 59, 52, 45, 38, 31, 39, 46, //
    53, 60, 61, 54, 47, 55, 62, 63,
];

/// Annex K luminance quantization table (quality 50), raster order.
const QUANT_LUMA: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, //
    12, 12, 14, 19, 26, 58, 60, 55, //
    14, 13, 16, 24, 40, 57, 69, 56, //
    14, 17, 22, 29, 51, 87, 80, 62, //
    18, 22, 37, 56, 68, 109, 103, 77, //
    24, 35, 55, 64, 81, 104, 113, 92, //
    49, 64, 78, 87, 103, 121, 120, 101, //
    72, 92, 95, 98, 112, 100, 103, 99,
];

/// Annex K chrominance quantization table (quality 50).
const QUANT_CHROMA: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, //
    18, 21, 26, 66, 99, 99, 99, 99, //
    24, 26, 56, 99, 99, 99, 99, 99, //
    47, 66, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99,
];

// Annex K standard Huffman tables (BITS counts per code length
// 1..=16, then the symbols in code order).
const DC_LUMA_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_LUMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const DC_CHROMA_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_CHROMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_LUMA_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
const AC_LUMA_VALS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];
const AC_CHROMA_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const AC_CHROMA_VALS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, px: u32) -> Image {
        Image::new(w, h, vec![px; (w * h) as usize])
    }

    /// Smooth photo-like gradient with colour variation.
    fn gradient(w: u32, h: u32) -> Image {
        let mut pixels = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = (x * 255 / w.max(1)) as u32;
                let g = (y * 255 / h.max(1)) as u32;
                let b = ((x + y) * 255 / (w + h).max(1)) as u32;
                pixels.push(0xff00_0000 | (r << 16) | (g << 8) | b);
            }
        }
        Image::new(w, h, pixels)
    }

    /// Decode with the tree's own JPEG decoder (render crate).
    fn round_trip(img: &Image, opts: JpegOptions) -> Image {
        let bytes = encode_jpeg_with_options(img, opts);
        assert!(bytes.starts_with(&[0xff, 0xd8]), "SOI");
        assert!(bytes.ends_with(&[0xff, 0xd9]), "EOI");
        let back = render::decode_image(&bytes).expect("own decoder accepts encoder output");
        assert_eq!((back.width, back.height), (img.width, img.height));
        back
    }

    fn psnr(a: &Image, b: &Image) -> f64 {
        let mut se = 0f64;
        for (pa, pb) in a.pixels.iter().zip(b.pixels.iter()) {
            for shift in [16, 8, 0] {
                let d = ((pa >> shift) & 0xff) as f64 - ((pb >> shift) & 0xff) as f64;
                se += d * d;
            }
        }
        let mse = se / (a.pixels.len() as f64 * 3.0);
        if mse == 0.0 {
            f64::INFINITY
        } else {
            10.0 * (255.0f64 * 255.0 / mse).log10()
        }
    }

    fn chan(px: u32, shift: u32) -> i32 {
        ((px >> shift) & 0xff) as i32
    }

    #[test]
    fn structure_markers_and_jfif() {
        let bytes = encode_jpeg(&gradient(32, 24), 90);
        // SOI, APP0 JFIF, then DQT/SOF0/DHT/SOS in order, EOI last.
        assert_eq!(&bytes[0..2], &[0xff, 0xd8]);
        assert_eq!(&bytes[2..4], &[0xff, 0xe0]);
        assert_eq!(&bytes[6..11], b"JFIF\0");
        let markers: Vec<u8> = bytes
            .windows(2)
            .filter(|w| w[0] == 0xff && w[1] != 0x00 && w[1] != 0xff)
            .map(|w| w[1])
            .collect();
        // Header markers appear in order before the scan; the scan
        // itself may contain stuffed 0xFF00 only (filtered above),
        // so any extra marker would be a bug here (no restarts).
        assert_eq!(markers, vec![0xd8, 0xe0, 0xdb, 0xc0, 0xc4, 0xda, 0xd9]);
    }

    #[test]
    fn round_trip_psnr_quality_90_and_50() {
        let src = gradient(96, 80);
        for (quality, floor) in [(90u8, 32.0f64), (50, 26.0)] {
            let back = round_trip(
                &src,
                JpegOptions {
                    quality,
                    ..JpegOptions::default()
                },
            );
            let p = psnr(&src, &back);
            assert!(p > floor, "quality {quality} PSNR {p:.1} dB <= {floor}");
        }
    }

    #[test]
    fn solid_colour_round_trips_closely() {
        let src = solid(40, 40, 0xffc8_3c28);
        let back = round_trip(&src, JpegOptions::default());
        for px in &back.pixels {
            assert!((chan(*px, 16) - 0xc8).abs() <= 3, "R off: {px:#x}");
            assert!((chan(*px, 8) - 0x3c).abs() <= 3, "G off: {px:#x}");
            assert!((chan(*px, 0) - 0x28).abs() <= 3, "B off: {px:#x}");
        }
    }

    #[test]
    fn odd_and_tiny_dimensions() {
        for (w, h) in [
            (1, 1),
            (1, 7),
            (7, 1),
            (7, 3),
            (17, 13),
            (15, 15),
            (16, 16),
            (31, 9),
        ] {
            let src = gradient(w, h);
            for subsampling in [JpegSubsampling::S420, JpegSubsampling::S444] {
                let back = round_trip(
                    &src,
                    JpegOptions {
                        quality: 92,
                        subsampling,
                        restart_interval: 0,
                    },
                );
                assert_eq!(back.pixels.len(), (w * h) as usize);
            }
        }
    }

    #[test]
    fn grayscale_stays_gray() {
        let mut pixels = Vec::new();
        for y in 0..32u32 {
            for x in 0..48u32 {
                let v = ((x * 4 + y * 3) % 256) as u32;
                pixels.push(0xff00_0000 | (v << 16) | (v << 8) | v);
            }
        }
        let src = Image::new(48, 32, pixels);
        let back = round_trip(&src, JpegOptions::default());
        for px in &back.pixels {
            let (r, g, b) = (chan(*px, 16), chan(*px, 8), chan(*px, 0));
            assert!(
                (r - g).abs() <= 4 && (g - b).abs() <= 4,
                "gray tinted: {px:#x}"
            );
        }
        assert!(psnr(&src, &back) > 30.0);
    }

    #[test]
    fn alpha_flattens_onto_white() {
        // Fully transparent black -> white; half-transparent red ->
        // pink (255, ~127, ~127); opaque stays put.
        let src = Image::new(
            48,
            16,
            (0..48 * 16)
                .map(|i| match i % 48 {
                    0..=15 => 0x0000_0000,
                    16..=31 => 0x80ff_0000,
                    _ => 0xff00_00ff,
                })
                .collect(),
        );
        let back = round_trip(
            &src,
            JpegOptions {
                quality: 95,
                subsampling: JpegSubsampling::S444,
                restart_interval: 0,
            },
        );
        let left = back.pixel(8, 8);
        assert!(chan(left, 16) > 248 && chan(left, 8) > 248 && chan(left, 0) > 248);
        let mid = back.pixel(24, 8);
        assert!(chan(mid, 16) > 240, "pink R: {mid:#x}");
        assert!((chan(mid, 8) - 127).abs() <= 8, "pink G: {mid:#x}");
        assert!((chan(mid, 0) - 127).abs() <= 8, "pink B: {mid:#x}");
        let right = back.pixel(40, 8);
        assert!(
            chan(right, 0) > 240 && chan(right, 16) < 16,
            "blue: {right:#x}"
        );
    }

    #[test]
    fn quality_controls_size_and_fidelity() {
        // Deterministic pseudo-noise so quality has something to
        // spend bits on.
        let mut state = 0x1234_5678u32;
        let mut pixels = Vec::new();
        for _ in 0..64 * 64 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            pixels.push(0xff00_0000 | (state >> 8) & 0x00ff_ffff);
        }
        let src = Image::new(64, 64, pixels);
        let lo = encode_jpeg(&src, 15);
        let hi = encode_jpeg(&src, 95);
        assert!(hi.len() > lo.len(), "q95 {} !> q15 {}", hi.len(), lo.len());
        let back_lo = render::decode_image(&lo).unwrap();
        let back_hi = render::decode_image(&hi).unwrap();
        assert!(psnr(&src, &back_hi) > psnr(&src, &back_lo));
        // Quality clamping: 0 and 255 behave as 1 and 100.
        assert_eq!(encode_jpeg(&src, 0), encode_jpeg(&src, 1));
        assert_eq!(encode_jpeg(&src, 255), encode_jpeg(&src, 100));
    }

    #[test]
    fn subsampling_444_beats_420_on_colour_edges() {
        // Sharp 1px red/blue vertical stripes: 4:2:0 chroma averaging
        // must lose more than 4:4:4.
        let mut pixels = Vec::new();
        for _y in 0..32 {
            for x in 0..64 {
                pixels.push(if x % 2 == 0 { 0xffff_0000 } else { 0xff00_00ff });
            }
        }
        let src = Image::new(64, 32, pixels);
        let p444 = psnr(
            &src,
            &round_trip(
                &src,
                JpegOptions {
                    quality: 90,
                    subsampling: JpegSubsampling::S444,
                    restart_interval: 0,
                },
            ),
        );
        let p420 = psnr(&src, &round_trip(&src, JpegOptions::default()));
        assert!(p444 > p420, "444 {p444:.1} !> 420 {p420:.1}");
    }

    #[test]
    fn restart_markers_decode_identically() {
        let src = gradient(64, 48);
        let plain = round_trip(&src, JpegOptions::default());
        let bytes = encode_jpeg_with_options(
            &src,
            JpegOptions {
                quality: 90,
                subsampling: JpegSubsampling::S420,
                restart_interval: 2,
            },
        );
        // DRI present and RST markers in the scan.
        assert!(bytes.windows(2).any(|w| w == [0xff, 0xdd]), "DRI");
        assert!(bytes.windows(2).any(|w| w == [0xff, 0xd0]), "RST0");
        assert!(bytes.windows(2).any(|w| w == [0xff, 0xd1]), "RST1");
        let back = render::decode_image(&bytes).expect("restart stream decodes");
        assert_eq!(back.pixels, plain.pixels);
    }

    #[test]
    fn empty_and_oversize_encode_to_nothing() {
        assert!(encode_jpeg(&Image::new(0, 0, Vec::new()), 90).is_empty());
        assert!(encode_jpeg(&Image::new(0, 5, Vec::new()), 90).is_empty());
    }

    #[test]
    fn fuzz_sizes_and_pixels_never_panic_and_decode() {
        let mut state = 0xdead_beefu32;
        let mut next = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state >> 16
        };
        for _ in 0..60 {
            let w = 1 + next() % 70;
            let h = 1 + next() % 70;
            let pixels: Vec<u32> = (0..w * h).map(|_| next() | 0xff00_0000).collect();
            let src = Image::new(w, h, pixels);
            let opts = JpegOptions {
                quality: (1 + next() % 100) as u8,
                subsampling: if next() % 2 == 0 {
                    JpegSubsampling::S420
                } else {
                    JpegSubsampling::S444
                },
                restart_interval: (next() % 5) as u16,
            };
            let back = round_trip(&src, opts);
            assert_eq!(back.pixels.len(), (w * h) as usize);
        }
    }
}
