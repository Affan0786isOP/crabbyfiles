//! MPEG audio synthesis: Layers I, II, and III decode to PCM.
//!
//! Honest scope, measured against FFmpeg 8.1.2 / libmp3lame
//! encodes and FFmpeg decodes (2026-12-16 matrix: mono, stereo,
//! joint/MS stereo, VBR, 24-320 kbit/s, all nine sample rates,
//! tonal and transient/short-block signals):
//! - Layer I and Layer II (MPEG-1/2/2.5, mono/stereo/dual/intensity
//!   joint stereo, CRC frames skipped over) synthesize real PCM
//!   at 55-63 dB SNR vs FFmpeg (the residual is the
//!   synthesis-window approximation below).
//! - Layer III synthesizes real PCM at 54-63 dB SNR vs FFmpeg
//!   across that matrix: ISO Huffman/band tables
//!   ([`crate::mp3_l3_tables`]), bit reservoir with seek priming,
//!   MPEG-1 scfsi and LSF scalefactor partitions, big-values and
//!   count1 Huffman decoding with linbits, requantization with
//!   pretab/subblock gain, MS and intensity joint stereo, short
//!   block reordering, alias reduction, long/short/start/end
//!   IMDCT with overlap-add, frequency inversion, and the shared
//!   polyphase filterbank. Intensity stereo and mixed blocks are
//!   implemented per spec and unit-tested, but libmp3lame did not
//!   emit either in the matrix, so those two paths have no
//!   encoder-fixture coverage yet. Corrupt or reservoir-starved
//!   frames conceal as silence and the reservoir keeps advancing,
//!   so the stream stays in sync.
//!
//! Synthesis window: instead of transcribing the standard's
//! 512-coefficient D table, the prototype is generated from a
//! cosine-windowed sinc whose 11 parameters were fitted to the
//! standard window's shape (relative error 0.13%, ~58 dB). The
//! kernel form is `out[j] += sum_a sum_i S[t-a][i] * h[32a+j] *
//! cos((2i+1)(32a+j+16)pi/64)`, calibrated end-to-end against
//! reference decodes; see the fixture test.

use crate::decoder::{DecodeError, DecodeResult};
use crate::mp3::{FrameHeader, MpegVersion};

/// MSB-first bit reader over one frame's payload.
pub struct BitReader<'a> {
    data: &'a [u8],
    pos: usize, // bit position
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    pub fn bits_read(&self) -> usize {
        self.pos
    }
    pub fn len_bits(&self) -> usize {
        self.data.len() * 8
    }
    /// Jump to an absolute bit position (granule ancillary skip
    /// and count1 checkpoint restore).
    pub fn seek_bits(&mut self, pos: usize) {
        self.pos = pos;
    }
    pub fn get(&mut self, n: u32) -> Option<u32> {
        if n == 0 {
            return Some(0);
        }
        if self.pos + n as usize > self.data.len() * 8 {
            return None;
        }
        let mut v = 0u32;
        for _ in 0..n {
            v = (v << 1) | ((self.data[self.pos >> 3] >> (7 - (self.pos & 7))) & 1) as u32;
            self.pos += 1;
        }
        Some(v)
    }
}

fn need(v: Option<u32>) -> DecodeResult<u32> {
    v.ok_or_else(|| DecodeError::Invalid("MPEG audio frame truncated".into()))
}

// ------------------------------------------------------------------
// Polyphase synthesis filterbank (shared by all layers)
// ------------------------------------------------------------------

/// Prototype window h[0..512]: cosine-windowed sinc fitted to the
/// ISO synthesis window (see module docs).
fn prototype() -> [f64; 512] {
    const SCALE: f64 = 42.9179;
    const WC: f64 = 0.017864950562750302 * std::f64::consts::PI;
    const A: [f64; 9] = [
        0.56291004,
        0.73324321,
        0.18478259,
        0.01123574,
        -0.00040874,
        0.00009772,
        0.00023353,
        0.00529609,
        -0.00421647,
    ];
    let mut h = [0f64; 512];
    for (n, slot) in h.iter_mut().enumerate() {
        let m = n as f64 - 256.0;
        let sinc = if m == 0.0 {
            WC / std::f64::consts::PI
        } else {
            (WC * m).sin() / (std::f64::consts::PI * m)
        };
        let mut w = 0.0;
        for (k, a) in A.iter().enumerate() {
            w += a * (k as f64 * std::f64::consts::PI * m / 256.0).cos();
        }
        *slot = SCALE * sinc * w;
    }
    h
}

/// 32-subband polyphase synthesis with per-channel history.
/// Feed one 32-wide subband vector per channel, get 32 PCM samples
/// per channel back.
pub struct Polyphase {
    /// kernel[delay][subband]
    kernel: Box<[[f32; 32]; 512]>,
    /// hist[ch][age][subband], age 0 = newest (ring via rotation).
    hist: [[[f32; 32]; 16]; 2],
    channels: usize,
}

impl Polyphase {
    pub fn new(channels: usize) -> Self {
        let h = prototype();
        let mut kernel = Box::new([[0f32; 32]; 512]);
        for (d, row) in kernel.iter_mut().enumerate() {
            for (i, slot) in row.iter_mut().enumerate() {
                *slot = (h[d]
                    * ((2 * i + 1) as f64 * (d + 16) as f64 * std::f64::consts::PI / 64.0).cos())
                    as f32;
            }
        }
        Self {
            kernel,
            hist: [[[0.0; 32]; 16]; 2],
            channels: channels.clamp(1, 2),
        }
    }

    pub fn reset(&mut self) {
        self.hist = [[[0.0; 32]; 16]; 2];
    }

    /// Push one subband block (`sub[ch][subband]`), append 32
    /// interleaved PCM frames to `out`.
    pub fn push(&mut self, sub: &[[f32; 32]; 2], out: &mut Vec<f32>) {
        for ch in 0..self.channels {
            self.hist[ch].rotate_right(1);
            self.hist[ch][0] = sub[ch];
        }
        for j in 0..32 {
            for ch in 0..self.channels {
                let mut acc = 0f32;
                for age in 0..16 {
                    let row = &self.kernel[age * 32 + j];
                    let s = &self.hist[ch][age];
                    for i in 0..32 {
                        acc += row[i] * s[i];
                    }
                }
                out.push(acc);
            }
        }
    }
}

// ------------------------------------------------------------------
// Layers I and II
// ------------------------------------------------------------------

fn scalefactor(index: u32) -> f32 {
    // 2 * 2^(-index/3); index 63 is unused by encoders but the
    // formula still gives a sane tiny value if it appears.
    2.0 * (-(index as f32) / 3.0).exp2()
}

fn requant(value: u32, levels: u32, sf: f32) -> f32 {
    ((2.0 * value as f32 + 1.0 - levels as f32) / levels as f32) * sf
}

/// Intensity-stereo bound: subbands at/above it share allocation
/// and samples between channels.
fn bound(header: &FrameHeader, sblimit: usize) -> usize {
    if header.channels == 2 && header.channel_mode == 1 {
        (((header.mode_extension as usize) + 1) * 4).min(sblimit)
    } else {
        sblimit
    }
}

/// Decode one Layer I frame, appending interleaved PCM to `out`.
/// Returns frames appended (384).
pub fn decode_layer1(
    header: &FrameHeader,
    frame: &[u8],
    synth: &mut Polyphase,
    out: &mut Vec<f32>,
) -> DecodeResult<usize> {
    let chs = header.channels as usize;
    let start = 4 + if header.crc_protected { 2 } else { 0 };
    let mut br = BitReader::new(frame.get(start..).unwrap_or(&[]));
    let bnd = bound(header, 32);
    let mut alloc = [[0u32; 32]; 2];
    for sb in 0..32 {
        if sb < bnd {
            for ch in 0..chs {
                alloc[ch][sb] = need(br.get(4))?;
            }
        } else {
            let a = need(br.get(4))?;
            alloc[0][sb] = a;
            alloc[1][sb] = a;
        }
        if alloc[0][sb] == 15 || alloc[1][sb] == 15 {
            return Err(DecodeError::Invalid(
                "Layer I allocation 15 is reserved".into(),
            ));
        }
    }
    let mut sf = [[1f32; 32]; 2];
    for sb in 0..32 {
        for ch in 0..chs {
            if alloc[ch][sb] != 0 {
                sf[ch][sb] = scalefactor(need(br.get(6))?);
            }
        }
    }
    let before = out.len();
    for _t in 0..12 {
        let mut sub = [[0f32; 32]; 2];
        for sb in 0..32 {
            if sb < bnd {
                for ch in 0..chs {
                    let a = alloc[ch][sb];
                    if a != 0 {
                        let levels = (1u32 << (a + 1)) - 1;
                        sub[ch][sb] = requant(need(br.get(a + 1))?, levels, sf[ch][sb]);
                    }
                }
            } else if alloc[0][sb] != 0 {
                let a = alloc[0][sb];
                let levels = (1u32 << (a + 1)) - 1;
                let v = need(br.get(a + 1))?;
                for ch in 0..chs {
                    sub[ch][sb] = requant(v, levels, sf[ch][sb]);
                }
            }
        }
        synth.push(&sub, out);
    }
    Ok((out.len() - before) / chs)
}

/// Layer II allocation table: (sblimit, row lookup by subband).
/// Rows are (field width, levels for allocation 1, 2, ...).
/// ISO/IEC 11172-3 tables B.2a-d and 13818-3 LSF table, as
/// summarized at fileformats.org/audio/lossy/mp3/layers-1-and-2
/// and verified against FFmpeg encodes at every disputed
/// rate/bitrate combination (table a at 56-80 kbit/s per channel
/// for all rates, b only above that at 44.1/32 kHz, c at <=48
/// except 32 kHz which uses d).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum L2Table {
    A,
    B,
    C,
    D,
    Lsf,
}

pub fn l2_table(header: &FrameHeader) -> L2Table {
    if header.version != MpegVersion::V1 {
        return L2Table::Lsf;
    }
    let per_channel = header.bitrate_kbps / header.channels.max(1) as u32;
    if per_channel >= 96 {
        if header.sample_rate == 48000 {
            L2Table::A
        } else {
            L2Table::B
        }
    } else if per_channel >= 56 {
        L2Table::A
    } else if header.sample_rate == 32000 {
        L2Table::D
    } else {
        L2Table::C
    }
}

fn l2_sblimit(table: L2Table) -> usize {
    match table {
        L2Table::A => 27,
        L2Table::B | L2Table::Lsf => 30,
        L2Table::C => 8,
        L2Table::D => 12,
    }
}

fn l2_row(table: L2Table, sb: usize) -> (u32, &'static [u32]) {
    const AB_0: &[u32] = &[
        3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767, 65535,
    ];
    const AB_3: &[u32] = &[
        3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 65535,
    ];
    const AB_11: &[u32] = &[3, 5, 7, 9, 15, 31, 65535];
    const AB_23: &[u32] = &[3, 5, 65535];
    const CD_0: &[u32] = &[
        3, 5, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767,
    ];
    const CD_2: &[u32] = &[3, 5, 9, 15, 31, 63, 127];
    const LSF_0: &[u32] = &[
        3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383,
    ];
    const LSF_4: &[u32] = &[3, 5, 9, 15, 31, 63, 127];
    const LSF_11: &[u32] = &[3, 5, 9];
    match table {
        L2Table::A | L2Table::B => match sb {
            0..=2 => (4, AB_0),
            3..=10 => (4, AB_3),
            11..=22 => (3, AB_11),
            _ => (2, AB_23),
        },
        L2Table::C | L2Table::D => match sb {
            0..=1 => (4, CD_0),
            _ => (3, CD_2),
        },
        L2Table::Lsf => match sb {
            0..=3 => (4, LSF_0),
            4..=10 => (3, LSF_4),
            _ => (2, LSF_11),
        },
    }
}

/// Decode one Layer II frame, appending interleaved PCM to `out`.
/// Returns frames appended (1152).
pub fn decode_layer2(
    header: &FrameHeader,
    frame: &[u8],
    synth: &mut Polyphase,
    out: &mut Vec<f32>,
) -> DecodeResult<usize> {
    let chs = header.channels as usize;
    let table = l2_table(header);
    let sblimit = l2_sblimit(table);
    let bnd = bound(header, sblimit);
    let start = 4 + if header.crc_protected { 2 } else { 0 };
    let mut br = BitReader::new(frame.get(start..).unwrap_or(&[]));

    let mut levels = [[0u32; 32]; 2];
    for sb in 0..sblimit {
        let (width, classes) = l2_row(table, sb);
        if sb < bnd {
            for ch in 0..chs {
                let a = need(br.get(width))?;
                if a != 0 {
                    levels[ch][sb] = classes[(a - 1) as usize];
                }
            }
        } else {
            let a = need(br.get(width))?;
            if a != 0 {
                levels[0][sb] = classes[(a - 1) as usize];
                levels[1][sb] = levels[0][sb];
            }
        }
    }
    let mut scfsi = [[0u32; 32]; 2];
    for sb in 0..sblimit {
        for ch in 0..chs {
            if levels[ch][sb] != 0 {
                scfsi[ch][sb] = need(br.get(2))?;
            }
        }
    }
    // sf[ch][sb][part], part = which third of the frame.
    let mut sf = [[[1f32; 3]; 32]; 2];
    for sb in 0..sblimit {
        for ch in 0..chs {
            if levels[ch][sb] == 0 {
                continue;
            }
            let stored = match scfsi[ch][sb] {
                0 => 3,
                2 => 1,
                _ => 2,
            };
            let mut vals = [1f32; 3];
            for v in vals.iter_mut().take(stored) {
                *v = scalefactor(need(br.get(6))?);
            }
            sf[ch][sb] = match scfsi[ch][sb] {
                0 => vals,
                1 => [vals[0], vals[0], vals[1]],
                2 => [vals[0], vals[0], vals[0]],
                _ => [vals[0], vals[1], vals[1]],
            };
        }
    }

    let before = out.len();
    // 12 groups of 3 subband samples; synthesize block by block so
    // PCM comes out in time order.
    let mut sub_blocks = [[[0f32; 32]; 2]; 36];
    for group in 0..12 {
        for sb in 0..sblimit {
            // Read this subband's samples once if shared above the
            // intensity bound, else per channel.
            let shared = sb >= bnd && chs == 2;
            for ch in 0..chs {
                if shared && ch == 1 {
                    continue;
                }
                let lv = levels[ch][sb];
                if lv == 0 {
                    continue;
                }
                let vs: [u32; 3] = match lv {
                    3 | 5 | 9 => {
                        let bits = match lv {
                            3 => 5,
                            5 => 7,
                            _ => 10,
                        };
                        let code = need(br.get(bits))?;
                        [code % lv, (code / lv) % lv, code / (lv * lv)]
                    }
                    _ => {
                        let bits = 32 - lv.leading_zeros(); // log2(lv+1)
                        [
                            need(br.get(bits))?,
                            need(br.get(bits))?,
                            need(br.get(bits))?,
                        ]
                    }
                };
                let part = group / 4;
                for (k, v) in vs.iter().enumerate() {
                    let t = group * 3 + k;
                    if shared {
                        for c in 0..2 {
                            sub_blocks[t][c][sb] = requant(*v, lv, sf[c][sb][part]);
                        }
                    } else {
                        sub_blocks[t][ch][sb] = requant(*v, lv, sf[ch][sb][part]);
                    }
                }
            }
        }
    }
    for block in &sub_blocks {
        synth.push(block, out);
    }
    Ok((out.len() - before) / chs)
}

// ------------------------------------------------------------------
// Layer III core (no ISO Huffman/band tables yet — see module docs)
// ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GranuleInfo {
    pub part2_3_length: u32,
    pub big_values: u32,
    pub global_gain: u32,
    pub scalefac_compress: u32,
    pub window_switching: bool,
    pub block_type: u32, // 0 normal, 1 start, 2 short, 3 end
    pub mixed_block: bool,
    pub table_select: [u32; 3],
    pub subblock_gain: [u32; 3],
    pub region0_count: u32,
    pub region1_count: u32,
    pub preflag: bool,
    pub scalefac_scale: bool,
    pub count1_table_select: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideInfo {
    pub main_data_begin: u32,
    /// MPEG-1 only; [channel][band group]. All false for LSF.
    pub scfsi: [[bool; 4]; 2],
    /// [granule][channel]; LSF has one granule.
    pub granules: Vec<[GranuleInfo; 2]>,
}

pub fn side_info_len(header: &FrameHeader) -> usize {
    match (header.version, header.channels) {
        (MpegVersion::V1, 1) => 17,
        (MpegVersion::V1, _) => 32,
        (_, 1) => 9,
        _ => 17,
    }
}

/// Parse Layer III side information from a whole frame.
pub fn parse_side_info(header: &FrameHeader, frame: &[u8]) -> DecodeResult<SideInfo> {
    if header.layer != 3 {
        return Err(DecodeError::Invalid("side info is Layer III only".into()));
    }
    let start = 4 + if header.crc_protected { 2 } else { 0 };
    let len = side_info_len(header);
    let bytes = frame
        .get(start..start + len)
        .ok_or_else(|| DecodeError::Invalid("Layer III frame too short for side info".into()))?;
    let mut br = BitReader::new(bytes);
    let chs = header.channels as usize;
    let lsf = header.version != MpegVersion::V1;
    let main_data_begin = need(br.get(if lsf { 8 } else { 9 }))?;
    let private_bits = match (lsf, chs) {
        (false, 1) => 5,
        (false, _) => 3,
        (true, 1) => 1,
        (true, _) => 2,
    };
    need(br.get(private_bits))?;
    let mut scfsi = [[false; 4]; 2];
    if !lsf {
        for ch in 0..chs {
            for band in 0..4 {
                scfsi[ch][band] = need(br.get(1))? != 0;
            }
        }
    }
    let granule_count = if lsf { 1 } else { 2 };
    let mut granules = Vec::with_capacity(granule_count);
    for _ in 0..granule_count {
        let mut pair = [GranuleInfo::default(); 2];
        for ch in 0..chs {
            let mut g = GranuleInfo {
                part2_3_length: need(br.get(12))?,
                big_values: need(br.get(9))?,
                global_gain: need(br.get(8))?,
                scalefac_compress: need(br.get(if lsf { 9 } else { 4 }))?,
                window_switching: need(br.get(1))? != 0,
                ..Default::default()
            };
            if g.window_switching {
                g.block_type = need(br.get(2))?;
                g.mixed_block = need(br.get(1))? != 0;
                g.table_select[0] = need(br.get(5))?;
                g.table_select[1] = need(br.get(5))?;
                for s in &mut g.subblock_gain {
                    *s = need(br.get(3))?;
                }
                g.region0_count = 7;
                g.region1_count = 36 - 7;
            } else {
                for t in &mut g.table_select {
                    *t = need(br.get(5))?;
                }
                g.region0_count = need(br.get(4))?;
                g.region1_count = need(br.get(3))?;
            }
            if !lsf {
                g.preflag = need(br.get(1))? != 0;
            }
            g.scalefac_scale = need(br.get(1))? != 0;
            g.count1_table_select = need(br.get(1))? != 0;
            pair[ch] = g;
        }
        granules.push(pair);
    }
    debug_assert_eq!(br.bits_read(), len * 8);
    Ok(SideInfo {
        main_data_begin,
        scfsi,
        granules,
    })
}

/// MPEG-1 scalefactor lengths (slen1, slen2) by scalefac_compress.
pub fn slen(scalefac_compress: u32) -> (u32, u32) {
    const TABLE: [(u32, u32); 16] = [
        (0, 0),
        (0, 1),
        (0, 2),
        (0, 3),
        (3, 0),
        (1, 1),
        (1, 2),
        (1, 3),
        (2, 1),
        (2, 2),
        (2, 3),
        (3, 1),
        (3, 2),
        (3, 3),
        (4, 2),
        (4, 3),
    ];
    TABLE[(scalefac_compress & 15) as usize]
}

/// Pre-emphasis table for long blocks (added to scalefactors of
/// bands 11.. when preflag is set).
pub const PRETAB: [u32; 22] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0,
];

/// Requantize one Huffman value: |is|^(4/3) scaled by global gain
/// and the (already pretab/subblock-adjusted) scalefactor exponent.
/// `sf_exp` is `(1 + scalefac_scale) * (scalefactor + pretab)` for
/// long blocks; short blocks add `4 * subblock_gain` instead of
/// the pretab term (callers fold that in).
pub fn requantize_l3(is: i32, global_gain: u32, sf_exp: f32) -> f32 {
    if is == 0 {
        return 0.0;
    }
    let mag = (is.unsigned_abs() as f32).powf(4.0 / 3.0);
    let gain = ((global_gain as f32 - 210.0) / 4.0 - sf_exp / 2.0).exp2();
    if is < 0 {
        -mag * gain
    } else {
        mag * gain
    }
}

/// A Huffman table as (code, code length, x, y) entries. The ISO
/// tables are not embedded yet; this engine is what will consume
/// them, and is tested with synthetic tables.
pub struct HuffmanTable {
    pub entries: &'static [(u32, u8, i32, i32)],
    pub linbits: u32,
}

impl HuffmanTable {
    /// Decode one big-values pair, including sign bits and the
    /// linbits extension when a magnitude hits 15.
    pub fn decode_pair(&self, br: &mut BitReader) -> Option<(i32, i32)> {
        let (mut x, mut y) = self.decode_raw(br)?;
        if x == 15 && self.linbits > 0 {
            x += br.get(self.linbits)? as i32;
        }
        if x != 0 && br.get(1)? != 0 {
            x = -x;
        }
        if y == 15 && self.linbits > 0 {
            y += br.get(self.linbits)? as i32;
        }
        if y != 0 && br.get(1)? != 0 {
            y = -y;
        }
        Some((x, y))
    }

    fn decode_raw(&self, br: &mut BitReader) -> Option<(i32, i32)> {
        let mut code = 0u32;
        for len in 1..=32u8 {
            code = (code << 1) | br.get(1)?;
            for &(c, l, x, y) in self.entries {
                if l == len && c == code {
                    return Some((x, y));
                }
            }
        }
        None
    }
}

/// Count1 quad table entry decode: (v, w, x, y) each 0/1 with sign
/// bits for the nonzero ones, in v,w,x,y order.
pub fn decode_quad(
    entries: &'static [(u32, u8, [i32; 4])],
    br: &mut BitReader,
) -> Option<[i32; 4]> {
    let mut code = 0u32;
    let mut vals = None;
    for len in 1..=32u8 {
        code = (code << 1) | br.get(1)?;
        for &(c, l, v) in entries {
            if l == len && c == code {
                vals = Some(v);
                break;
            }
        }
        if vals.is_some() {
            break;
        }
    }
    let mut vals = vals?;
    for v in &mut vals {
        if *v != 0 && br.get(1)? != 0 {
            *v = -*v;
        }
    }
    Some(vals)
}

/// Alias-reduction butterflies across the first `boundaries`
/// subband boundaries (31 for long blocks, `mixed_long_subbands
/// - 1` for mixed blocks, 0 for short blocks). `xr` is
/// [subband][18] flattened.
pub fn alias_reduction(xr: &mut [f32; 576], boundaries: usize) {
    // cs/ca pairs; cs^2 + ca^2 = 1 (energy-preserving rotation).
    const CS: [f32; 8] = [
        0.8574929, 0.8817420, 0.9496286, 0.9833146, 0.9955178, 0.9991606, 0.9998992, 0.9999937,
    ];
    const CA: [f32; 8] = [
        -0.5144958, -0.4717320, -0.3133775, -0.1819132, -0.0945742, -0.0409656, -0.0141986,
        -0.0035500,
    ];
    for sb in 0..boundaries.min(31) {
        for i in 0..8 {
            let a_idx = sb * 18 + 17 - i;
            let b_idx = (sb + 1) * 18 + i;
            let (a, b) = (xr[a_idx], xr[b_idx]);
            xr[a_idx] = a * CS[i] - b * CA[i];
            xr[b_idx] = b * CS[i] + a * CA[i];
        }
    }
}

fn imdct_window(block_type: u32) -> [f64; 36] {
    let mut w = [0f64; 36];
    let pi = std::f64::consts::PI;
    match block_type {
        1 => {
            // start
            for (i, slot) in w.iter_mut().enumerate() {
                *slot = match i {
                    0..=17 => (pi / 36.0 * (i as f64 + 0.5)).sin(),
                    18..=23 => 1.0,
                    24..=29 => (pi / 12.0 * (i as f64 - 18.0 + 0.5)).sin(),
                    _ => 0.0,
                };
            }
        }
        3 => {
            // end
            for (i, slot) in w.iter_mut().enumerate() {
                *slot = match i {
                    0..=5 => 0.0,
                    6..=11 => (pi / 12.0 * (i as f64 - 6.0 + 0.5)).sin(),
                    12..=17 => 1.0,
                    _ => (pi / 36.0 * (i as f64 + 0.5)).sin(),
                };
            }
        }
        _ => {
            for (i, slot) in w.iter_mut().enumerate() {
                *slot = (pi / 36.0 * (i as f64 + 0.5)).sin();
            }
        }
    }
    w
}

/// IMDCT + overlap-add state for one channel (18-sample overlap
/// per subband).
pub struct Imdct {
    overlap: [[f32; 18]; 32],
}

impl Default for Imdct {
    fn default() -> Self {
        Self::new()
    }
}

impl Imdct {
    pub fn new() -> Self {
        Self {
            overlap: [[0.0; 18]; 32],
        }
    }
    pub fn reset(&mut self) {
        self.overlap = [[0.0; 18]; 32];
    }

    /// One granule: `xr` is requantized [subband][18] (short-block
    /// values already reordered to [window][6] within each
    /// subband). Returns time-domain subband samples in the same
    /// [subband][18] layout, ready for frequency inversion +
    /// polyphase.
    pub fn granule(
        &mut self,
        xr: &[f32; 576],
        block_type: u32,
        mixed_block: bool,
        mixed_long_subbands: usize,
    ) -> [f32; 576] {
        let pi = std::f64::consts::PI;
        let mut out = [0f32; 576];
        for sb in 0..32 {
            let short = block_type == 2 && !(mixed_block && sb < mixed_long_subbands);
            let mut time = [0f64; 36];
            if short {
                // Three 12-point IMDCTs at offsets 6, 12, 18
                // (window w occupies 6+6w .. 17+6w of the 36).
                for win in 0..3 {
                    for n in 0..12 {
                        let window = (pi / 12.0 * (n as f64 + 0.5)).sin();
                        let mut acc = 0f64;
                        for k in 0..6 {
                            let x = xr[sb * 18 + win * 6 + k] as f64;
                            acc += x * (pi / 12.0 * (n as f64 + 3.5) * (2 * k + 1) as f64).cos();
                        }
                        time[6 + win * 6 + n] += window * acc;
                    }
                }
            } else {
                let w = imdct_window(block_type);
                for n in 0..36 {
                    let mut acc = 0f64;
                    for k in 0..18 {
                        let x = xr[sb * 18 + k] as f64;
                        acc += x * (pi / 36.0 * (n as f64 + 9.5) * (2 * k + 1) as f64).cos();
                    }
                    time[n] = w[n] * acc;
                }
            }
            for t in 0..18 {
                out[sb * 18 + t] = time[t] as f32 + self.overlap[sb][t];
                self.overlap[sb][t] = time[t + 18] as f32;
            }
        }
        out
    }
}

/// Frequency inversion: negate odd subbands at odd time slots,
/// then hand 18 subband blocks to the polyphase filterbank.
pub fn granule_to_pcm(
    subband_time: &[f32; 576],
    synth: &mut Polyphase,
    channel: usize,
    out: &mut Vec<f32>,
) {
    // Polyphase is stereo-capable; for a single channel feed the
    // other slot zeros and let the caller's channel count decide
    // what is emitted. Callers decoding stereo interleave by
    // running both channels through one Polyphase per granule
    // pair instead — see `granule_pair_to_pcm`.
    let mut blocks = [[[0f32; 32]; 2]; 18];
    for t in 0..18 {
        for sb in 0..32 {
            let mut v = subband_time[sb * 18 + t];
            if sb % 2 == 1 && t % 2 == 1 {
                v = -v;
            }
            blocks[t][channel.min(1)][sb] = v;
        }
    }
    for block in &blocks {
        synth.push(block, out);
    }
}

/// Stereo version of [`granule_to_pcm`].
pub fn granule_pair_to_pcm(
    left: &[f32; 576],
    right: &[f32; 576],
    synth: &mut Polyphase,
    out: &mut Vec<f32>,
) {
    let mut blocks = [[[0f32; 32]; 2]; 18];
    for (ch, src) in [left, right].iter().enumerate() {
        for t in 0..18 {
            for sb in 0..32 {
                let mut v = src[sb * 18 + t];
                if sb % 2 == 1 && t % 2 == 1 {
                    v = -v;
                }
                blocks[t][ch][sb] = v;
            }
        }
    }
    for block in &blocks {
        synth.push(block, out);
    }
}

// ------------------------------------------------------------------
// Layer III granule decoding: scalefactors, Huffman spectrum,
// requantization, joint stereo, reorder, alias reduction, IMDCT,
// polyphase PCM. Tables in `crate::mp3_l3_tables`.
// ------------------------------------------------------------------

use crate::mp3_l3_tables::{
    lsf_slen, sfb_long_starts, sfb_short_starts, COUNT1_A, COUNT1_B, HUFF_TREES, LINBITS,
    LSF_PARTITIONS_LONG, LSF_PARTITIONS_MIXED, LSF_PARTITIONS_SHORT,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BlockKind {
    Long,
    Short,
    Mixed,
}

#[derive(Clone, Copy, Default)]
struct Scalefactors {
    /// Long bands 0..=21 (band 21 is not transmitted; 0, or the
    /// intensity position copied from band 20 during stereo).
    long: [u32; 22],
    /// Short bands 0..=12 per window (band 12 not transmitted).
    short: [[u32; 3]; 13],
    /// Bits each band's scalefactor was stored with (LSF
    /// intensity-stereo illegal-position check).
    long_slen: [u32; 22],
    short_slen: [u32; 13],
    preflag: bool,
}

/// Streaming Layer III state: the bit reservoir (main-data bytes
/// preceding the current frame), per-channel IMDCT overlap, and
/// granule-0 scalefactors for MPEG-1 scfsi reuse.
pub struct Layer3State {
    reservoir: Vec<u8>,
    imdct: [Imdct; 2],
    prev_long_sf: [[u32; 21]; 2],
}

impl Default for Layer3State {
    fn default() -> Self {
        Self::new()
    }
}

impl Layer3State {
    pub fn new() -> Self {
        Self {
            reservoir: Vec::new(),
            imdct: [Imdct::new(), Imdct::new()],
            prev_long_sf: [[0; 21]; 2],
        }
    }

    /// Clear synthesis state (IMDCT overlap, scfsi) but keep the
    /// reservoir: after a corrupt frame the main-data stream
    /// position must still advance for the next frame.
    pub fn reset_synthesis(&mut self) {
        self.imdct[0].reset();
        self.imdct[1].reset();
        self.prev_long_sf = [[0; 21]; 2];
    }

    /// Full reset including the reservoir (stream restart).
    pub fn reset(&mut self) {
        self.reservoir.clear();
        self.reset_synthesis();
    }

    /// Prime the reservoir with main-data bytes from frames
    /// before a seek target, so the target frame's
    /// `main_data_begin` can reach back into them. Only the last
    /// 1024 bytes are kept (the reach is at most 511).
    pub fn prime_reservoir(&mut self, bytes: &[u8]) {
        self.reservoir.clear();
        let keep = bytes.len().min(1024);
        self.reservoir
            .extend_from_slice(&bytes[bytes.len() - keep..]);
    }

    fn advance_reservoir(&mut self, main: &[u8]) {
        self.reservoir.extend_from_slice(main);
        if self.reservoir.len() > 1024 {
            let drop = self.reservoir.len() - 1024;
            self.reservoir.drain(..drop);
        }
    }
}

/// Main-data region of a Layer III frame (after header, CRC, and
/// side information): the bytes that form the reservoir stream.
pub fn layer3_main_data<'a>(header: &FrameHeader, frame: &'a [u8]) -> &'a [u8] {
    let start = 4 + if header.crc_protected { 2 } else { 0 } + side_info_len(header);
    frame.get(start..).unwrap_or(&[])
}

fn block_kind(g: &GranuleInfo) -> BlockKind {
    if g.window_switching && g.block_type == 2 {
        if g.mixed_block {
            BlockKind::Mixed
        } else {
            BlockKind::Short
        }
    } else {
        BlockKind::Long
    }
}

/// Long bands in a mixed block / long subbands in a mixed block,
/// by sample rate. The split is the first two subbands (36
/// lines), four subbands (72 lines) at 8 kHz.
fn mixed_split(sample_rate: u32) -> (usize, usize, usize) {
    // (long bands, long subbands, long lines)
    match sample_rate {
        44100 | 48000 | 32000 => (8, 2, 36),
        8000 => (6, 4, 72),
        _ => (6, 2, 36), // LSF rates
    }
}

/// Read one granule/channel's scalefactors (part 2). `scfsi` is
/// the frame's scfsi flags for this channel, `prev` the previous
/// granule's long scalefactors (MPEG-1 granule 1 reuse), and
/// `intensity_right` selects the LSF intensity slen tables.
#[allow(clippy::too_many_arguments)]
fn read_scalefactors(
    header: &FrameHeader,
    g: &GranuleInfo,
    kind: BlockKind,
    scfsi: [bool; 4],
    prev: &[u32; 21],
    granule_index: usize,
    intensity_right: bool,
    br: &mut BitReader,
) -> DecodeResult<Scalefactors> {
    let mut sf = Scalefactors::default();
    let lsf = header.version != MpegVersion::V1;
    if !lsf {
        let (slen1, slen2) = slen(g.scalefac_compress);
        sf.preflag = g.preflag;
        match kind {
            BlockKind::Long => {
                // scfsi groups: bands 0-5, 6-10, 11-15, 16-20.
                const GROUPS: [(usize, usize); 4] = [(0, 6), (6, 11), (11, 16), (16, 21)];
                for band in 0..21 {
                    let bits = if band < 11 { slen1 } else { slen2 };
                    sf.long_slen[band] = bits;
                    let group = GROUPS.iter().position(|&(_, end)| band < end).unwrap();
                    if granule_index == 1 && scfsi[group] {
                        sf.long[band] = prev[band];
                    } else {
                        sf.long[band] = need(br.get(bits))?;
                    }
                }
            }
            BlockKind::Short => {
                for band in 0..12 {
                    let bits = if band < 6 { slen1 } else { slen2 };
                    sf.short_slen[band] = bits;
                    for win in 0..3 {
                        sf.short[band][win] = need(br.get(bits))?;
                    }
                }
            }
            BlockKind::Mixed => {
                let (long_bands, _, _) = mixed_split(header.sample_rate);
                for band in 0..long_bands {
                    sf.long_slen[band] = slen1;
                    sf.long[band] = need(br.get(slen1))?;
                }
                for band in 3..12 {
                    let bits = if band < 6 { slen1 } else { slen2 };
                    sf.short_slen[band] = bits;
                    for win in 0..3 {
                        sf.short[band][win] = need(br.get(bits))?;
                    }
                }
            }
        }
        return Ok(sf);
    }
    // LSF: four slen values covering partition counts of the
    // scalefactors in transmission order.
    let (slens, preflag, partition) = lsf_slen(g.scalefac_compress, intensity_right);
    sf.preflag = preflag;
    let counts = match kind {
        BlockKind::Long => LSF_PARTITIONS_LONG[partition],
        BlockKind::Short => LSF_PARTITIONS_SHORT[partition],
        BlockKind::Mixed => LSF_PARTITIONS_MIXED[partition],
    };
    // Flattened transmission-order destinations.
    #[derive(Clone, Copy)]
    enum Dest {
        Long(usize),
        Short(usize, usize),
    }
    let mut dests: Vec<Dest> = Vec::with_capacity(36);
    match kind {
        BlockKind::Long => {
            for band in 0..21 {
                dests.push(Dest::Long(band));
            }
        }
        BlockKind::Short => {
            for band in 0..12 {
                for win in 0..3 {
                    dests.push(Dest::Short(band, win));
                }
            }
        }
        BlockKind::Mixed => {
            let (long_bands, _, _) = mixed_split(header.sample_rate);
            for band in 0..long_bands {
                dests.push(Dest::Long(band));
            }
            for band in 3..12 {
                for win in 0..3 {
                    dests.push(Dest::Short(band, win));
                }
            }
        }
    }
    let mut idx = 0usize;
    for (part, &count) in counts.iter().enumerate() {
        for _ in 0..count {
            let Some(&dest) = dests.get(idx) else { break };
            idx += 1;
            let value = need(br.get(slens[part]))?;
            match dest {
                Dest::Long(band) => {
                    sf.long[band] = value;
                    sf.long_slen[band] = slens[part];
                }
                Dest::Short(band, win) => {
                    sf.short[band][win] = value;
                    sf.short_slen[band] = slens[part];
                }
            }
        }
    }
    Ok(sf)
}

/// Decode one big-values pair from an ISO Huffman tree,
/// including linbits extension and sign bits.
fn decode_huff_pair(table: u32, br: &mut BitReader) -> Option<(i32, i32)> {
    if table == 0 {
        return Some((0, 0));
    }
    let tree = HUFF_TREES.get(table as usize).copied()?;
    if tree.is_empty() {
        return None; // tables 4 and 14 are not used
    }
    let mut pos = 0usize;
    let value = loop {
        let entry = *tree.get(pos)?;
        pos += 1;
        if entry >= 0 {
            break entry as i32;
        }
        if br.get(1)? == 1 {
            pos += (-entry) as usize;
        }
    };
    let (mut x, mut y) = (value / 16, value % 16);
    let linbits = LINBITS[table as usize];
    if x == 15 && linbits > 0 {
        x += br.get(linbits)? as i32;
    }
    if x != 0 && br.get(1)? != 0 {
        x = -x;
    }
    if y == 15 && linbits > 0 {
        y += br.get(linbits)? as i32;
    }
    if y != 0 && br.get(1)? != 0 {
        y = -y;
    }
    Some((x, y))
}

/// Decode one count1 quadruple (v, w, x, y) with sign bits.
fn decode_count1(table_select: bool, br: &mut BitReader) -> Option<[i32; 4]> {
    let codes = if table_select { &COUNT1_B } else { &COUNT1_A };
    let mut code = 0u32;
    let mut pattern = None;
    for len in 1..=6u8 {
        code = (code << 1) | br.get(1)?;
        for (p, &(c, l)) in codes.iter().enumerate() {
            if l == len && c as u32 == code {
                pattern = Some(p);
                break;
            }
        }
        if pattern.is_some() {
            break;
        }
    }
    let pattern = pattern?;
    let mut vals = [
        ((pattern >> 3) & 1) as i32,
        ((pattern >> 2) & 1) as i32,
        ((pattern >> 1) & 1) as i32,
        (pattern & 1) as i32,
    ];
    for v in &mut vals {
        if *v != 0 && br.get(1)? != 0 {
            *v = -*v;
        }
    }
    Some(vals)
}

/// Per-line metadata in IMDCT layout, for requantization and
/// joint-stereo processing.
#[derive(Clone, Copy, Default)]
struct LineMeta {
    /// Band order index (frequency-ordered; mixed short bands
    /// continue after the mixed long bands).
    order: usize,
    /// Scalefactor exponent term for `requantize_l3`.
    sf_exp: f32,
    /// Intensity-stereo position (right channel scalefactor).
    position: u32,
    /// Bits the position was stored with.
    position_slen: u32,
}

struct GranuleChannel {
    /// Requantized spectrum in IMDCT [subband][18] layout.
    xr: [f32; 576],
    meta: [LineMeta; 576],
    /// Highest band order with a nonzero coded value, if any.
    highest_nonzero_order: Option<usize>,
}

/// Decode one granule/channel: scalefactors + Huffman spectrum +
/// requantization. `end_bit` is the granule's part2_3 boundary
/// in the reservoir buffer; the reader is left there.
#[allow(clippy::too_many_arguments)]
fn decode_granule_channel(
    header: &FrameHeader,
    g: &GranuleInfo,
    scfsi: [bool; 4],
    prev: &[u32; 21],
    granule_index: usize,
    intensity_right: bool,
    br: &mut BitReader,
    end_bit: usize,
) -> DecodeResult<(GranuleChannel, Scalefactors)> {
    let kind = block_kind(g);
    if g.part2_3_length == 0 {
        // Silent granule (e.g. the Xing/Info frame): no part 2
        // or part 3 bits at all.
        return Ok((
            GranuleChannel {
                xr: [0.0; 576],
                meta: [LineMeta::default(); 576],
                highest_nonzero_order: None,
            },
            Scalefactors::default(),
        ));
    }
    if g.big_values > 288 {
        return Err(DecodeError::Invalid(format!(
            "Layer III big_values {} > 288",
            g.big_values
        )));
    }
    let sf = read_scalefactors(
        header,
        g,
        kind,
        scfsi,
        prev,
        granule_index,
        intensity_right,
        br,
    )?;
    if br.bits_read() > end_bit {
        return Err(DecodeError::Invalid(
            "Layer III scalefactors overrun part2_3_length".into(),
        ));
    }

    // Stored-order line metadata + IMDCT layout index per line.
    let long_starts = sfb_long_starts(header.sample_rate);
    let short_starts = sfb_short_starts(header.sample_rate);
    let (mixed_long_bands, _, mixed_long_lines) = mixed_split(header.sample_rate);
    let scalefac_mult = 1.0 + if g.scalefac_scale { 1.0 } else { 0.0 };
    let mut layout = [0usize; 576];
    let mut meta = [LineMeta::default(); 576];
    let mut stored = 0usize;
    let mut push_line = |layout_idx: usize, m: LineMeta, stored: &mut usize| {
        layout[*stored] = layout_idx;
        meta[layout_idx] = m;
        *stored += 1;
    };
    match kind {
        BlockKind::Long => {
            for band in 0..22 {
                let pretab = if sf.preflag { PRETAB[band] } else { 0 };
                let m = LineMeta {
                    order: band,
                    sf_exp: scalefac_mult * (sf.long[band] + pretab) as f32,
                    position: if band == 21 {
                        sf.long[20]
                    } else {
                        sf.long[band]
                    },
                    position_slen: if band == 21 {
                        sf.long_slen[20]
                    } else {
                        sf.long_slen[band]
                    },
                };
                for line in long_starts[band]..long_starts[band + 1] {
                    push_line(line, m, &mut stored);
                }
            }
        }
        BlockKind::Short | BlockKind::Mixed => {
            let first_short_band = if kind == BlockKind::Mixed { 3 } else { 0 };
            if kind == BlockKind::Mixed {
                for band in 0..mixed_long_bands {
                    let pretab = if sf.preflag { PRETAB[band] } else { 0 };
                    let m = LineMeta {
                        order: band,
                        sf_exp: scalefac_mult * (sf.long[band] + pretab) as f32,
                        position: sf.long[band],
                        position_slen: sf.long_slen[band],
                    };
                    for line in long_starts[band]..long_starts[band + 1] {
                        push_line(line, m, &mut stored);
                    }
                }
            }
            for band in first_short_band..13 {
                for win in 0..3 {
                    let order = if kind == BlockKind::Mixed {
                        mixed_long_bands + (band - 3)
                    } else {
                        band
                    };
                    let m = LineMeta {
                        order,
                        sf_exp: scalefac_mult * sf.short[band][win] as f32
                            + 4.0 * g.subblock_gain[win] as f32,
                        position: if band == 12 {
                            sf.short[11][win]
                        } else {
                            sf.short[band][win]
                        },
                        position_slen: if band == 12 {
                            sf.short_slen[11]
                        } else {
                            sf.short_slen[band]
                        },
                    };
                    for i in short_starts[band]..short_starts[band + 1] {
                        // Frequency line of this window sample,
                        // then its [subband][window*6+k] slot.
                        let freq = if kind == BlockKind::Mixed {
                            mixed_long_lines + 3 * (i - short_starts[3]) + win
                        } else {
                            3 * i + win
                        };
                        let layout_idx = (freq / 18) * 18 + win * 6 + (freq % 18) / 3;
                        push_line(layout_idx, m, &mut stored);
                    }
                }
            }
        }
    }
    debug_assert_eq!(stored, 576);

    // Huffman region boundaries in stored lines.
    let (region0_end, region1_end) = match kind {
        BlockKind::Long => {
            let r0 = long_starts[(g.region0_count as usize + 1).min(22)];
            let r1_idx = g.region0_count as usize + g.region1_count as usize + 2;
            let r1 = if r1_idx >= 22 {
                576
            } else {
                long_starts[r1_idx]
            };
            (r0, r1)
        }
        BlockKind::Mixed => (mixed_long_lines, 576),
        // Window-switching blocks: table_select[0] covers the
        // first two subbands (four at 8 kHz), table_select[1]
        // the rest. (Measured: any other boundary garbles
        // short-block granules against FFmpeg decodes.)
        BlockKind::Short => (mixed_long_lines, 576),
    };

    let mut is = [0i32; 576];
    let big_lines = (g.big_values as usize * 2).min(576);
    let mut line = 0usize;
    while line < big_lines {
        let table = if line < region0_end {
            g.table_select[0]
        } else if line < region1_end {
            g.table_select[1]
        } else {
            g.table_select[2]
        };
        let (x, y) = decode_huff_pair(table, br).ok_or_else(|| {
            DecodeError::Invalid(format!("Layer III Huffman decode failed (table {table})"))
        })?;
        is[line] = x;
        if line + 1 < 576 {
            is[line + 1] = y;
        }
        line += 2;
    }
    if br.bits_read() > end_bit {
        return Err(DecodeError::Invalid(
            "Layer III Huffman data overruns part2_3_length".into(),
        ));
    }
    // Count1 quadruples until the granule's bits run out. A
    // quadruple that would cross the boundary is dropped.
    while line + 4 <= 576 && br.bits_read() < end_bit {
        let checkpoint = br.bits_read();
        match decode_count1(g.count1_table_select, br) {
            Some(vals) if br.bits_read() <= end_bit => {
                is[line..line + 4].copy_from_slice(&vals);
                line += 4;
            }
            _ => {
                br.seek_bits(checkpoint);
                break;
            }
        }
    }
    br.seek_bits(end_bit);

    let mut xr = [0f32; 576];
    let mut highest_nonzero_order: Option<usize> = None;
    for (stored_idx, &value) in is.iter().enumerate() {
        if value == 0 {
            continue;
        }
        let layout_idx = layout[stored_idx];
        let m = meta[layout_idx];
        xr[layout_idx] = requantize_l3(value, g.global_gain, m.sf_exp);
        highest_nonzero_order = Some(match highest_nonzero_order {
            Some(h) => h.max(m.order),
            None => m.order,
        });
    }
    Ok((
        GranuleChannel {
            xr,
            meta,
            highest_nonzero_order,
        },
        sf,
    ))
}

/// Joint-stereo processing for one granule, in place on the
/// requantized spectra. Intensity stereo applies to bands above
/// the right channel's highest nonzero band with a legal
/// position; MS stereo applies everywhere else it is enabled.
fn stereo_process(
    header: &FrameHeader,
    right_granule: &GranuleInfo,
    left: &mut GranuleChannel,
    right: &mut GranuleChannel,
) {
    if header.channel_mode != 1 {
        return; // stereo / dual channel: channels are independent
    }
    let intensity = header.mode_extension & 0x01 != 0;
    let ms = header.mode_extension & 0x02 != 0;
    if !intensity && !ms {
        return;
    }
    let lsf = header.version != MpegVersion::V1;
    let bound = right.highest_nonzero_order.map(|h| h as i32).unwrap_or(-1);
    let intensity_scale = right_granule.scalefac_compress & 1 != 0;
    for idx in 0..576 {
        let m = right.meta[idx];
        let illegal = if lsf {
            m.position_slen == 0 || m.position >= (1u32 << m.position_slen) - 1
        } else {
            m.position >= 7
        };
        if intensity && (m.order as i32) > bound && !illegal {
            let v = left.xr[idx];
            let (l, r) = if lsf {
                let step = if intensity_scale {
                    2f32.powf(-0.25)
                } else {
                    2f32.powf(-0.5)
                };
                if m.position % 2 == 0 {
                    (v, v * step.powi((m.position / 2) as i32))
                } else {
                    (v * step.powi(((m.position + 1) / 2) as i32), v)
                }
            } else if m.position == 6 {
                (v, 0.0)
            } else {
                let ratio = (m.position as f32 * std::f32::consts::PI / 12.0).tan();
                (v * ratio / (1.0 + ratio), v / (1.0 + ratio))
            };
            left.xr[idx] = l;
            right.xr[idx] = r;
        } else if ms {
            let (mid, side) = (left.xr[idx], right.xr[idx]);
            let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
            left.xr[idx] = (mid + side) * inv_sqrt2;
            right.xr[idx] = (mid - side) * inv_sqrt2;
        }
    }
}

/// Decode one Layer III frame, appending interleaved PCM to
/// `out`. Returns frames appended (1152 MPEG-1, 576 LSF).
///
/// The bit reservoir is advanced even when the frame cannot be
/// decoded (insufficient reservoir after a seek, or corrupt
/// granule data), so the stream stays in sync; such frames
/// produce silence through the IMDCT overlap rather than an
/// error. Errors are reserved for frames too short to hold
/// side information.
pub fn decode_layer3(
    header: &FrameHeader,
    frame: &[u8],
    state: &mut Layer3State,
    synth: &mut Polyphase,
    out: &mut Vec<f32>,
) -> DecodeResult<usize> {
    let chs = header.channels as usize;
    let main = layer3_main_data(header, frame).to_vec();
    let side = parse_side_info(header, frame);
    // Assemble the granule bit buffer: main_data_begin bytes of
    // reservoir followed by this frame's main data. The
    // reservoir then advances by this frame's main data,
    // whatever happens below.
    let side = match side {
        Ok(side) => side,
        Err(e) => {
            state.advance_reservoir(&main);
            return Err(e);
        }
    };
    let mdb = side.main_data_begin as usize;
    let reservoir_ok = mdb <= state.reservoir.len();
    let mut buffer: Vec<u8> = Vec::with_capacity(mdb + main.len());
    if reservoir_ok {
        buffer.extend_from_slice(&state.reservoir[state.reservoir.len() - mdb..]);
    }
    buffer.extend_from_slice(&main);
    state.advance_reservoir(&main);

    let granule_count = side.granules.len();
    let before = out.len();
    let intensity = header.channel_mode == 1 && header.mode_extension & 0x01 != 0;
    let mut br = BitReader::new(&buffer);
    for (gr, pair) in side.granules.iter().enumerate() {
        let mut channels: Vec<GranuleChannel> = Vec::with_capacity(chs);
        let mut decode_ok = reservoir_ok;
        for ch in 0..chs {
            let g = &pair[ch];
            let end_bit = br.bits_read() + g.part2_3_length as usize;
            if end_bit > br.len_bits() {
                decode_ok = false;
                // Still walk past this granule's declared length
                // if the buffer allows, to stay aligned.
                br.seek_bits(end_bit.min(br.len_bits()));
                channels.push(GranuleChannel {
                    xr: [0.0; 576],
                    meta: [LineMeta::default(); 576],
                    highest_nonzero_order: None,
                });
                continue;
            }
            let prev = state.prev_long_sf[ch];
            match decode_granule_channel(
                header,
                g,
                side.scfsi[ch],
                &prev,
                gr,
                intensity && ch == 1,
                &mut br,
                end_bit,
            ) {
                Ok((channel, sf)) => {
                    if gr == 0 {
                        state.prev_long_sf[ch].copy_from_slice(&sf.long[..21]);
                    }
                    channels.push(channel);
                }
                Err(_) => {
                    decode_ok = false;
                    br.seek_bits(end_bit);
                    channels.push(GranuleChannel {
                        xr: [0.0; 576],
                        meta: [LineMeta::default(); 576],
                        highest_nonzero_order: None,
                    });
                }
            }
        }
        if !decode_ok {
            // Conceal: silence spectrum through the IMDCT so the
            // overlap drains instead of repeating stale audio.
            for channel in &mut channels {
                channel.xr = [0.0; 576];
            }
        } else if chs == 2 {
            let (left, right) = channels.split_at_mut(1);
            stereo_process(header, &pair[1], &mut left[0], &mut right[0]);
        }
        // Alias reduction + IMDCT per channel, then polyphase.
        let (_, mixed_long_subbands, _) = mixed_split(header.sample_rate);
        let mut time = [[0f32; 576]; 2];
        for ch in 0..chs {
            let kind = block_kind(&pair[ch]);
            let boundaries = match kind {
                BlockKind::Long => 31,
                BlockKind::Mixed => mixed_long_subbands - 1,
                BlockKind::Short => 0,
            };
            alias_reduction(&mut channels[ch].xr, boundaries);
            time[ch] = state.imdct[ch].granule(
                &channels[ch].xr,
                pair[ch].block_type,
                pair[ch].mixed_block,
                mixed_long_subbands,
            );
        }
        if chs == 2 {
            granule_pair_to_pcm(&time[0], &time[1], synth, out);
        } else {
            granule_to_pcm(&time[0], synth, 0, out);
        }
    }
    debug_assert_eq!((out.len() - before) / chs, granule_count * 576);
    Ok((out.len() - before) / chs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp3::parse_frame_header;

    fn unhex(s: &str) -> Vec<u8> {
        let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn polyphase_silence_and_impulse() {
        let mut synth = Polyphase::new(1);
        let mut out = Vec::new();
        for _ in 0..20 {
            synth.push(&[[0.0; 32]; 2], &mut out);
        }
        assert!(out.iter().all(|v| *v == 0.0));
        // A DC subband-0 input settles to a constant (the
        // prototype's DC gain): after the 512-sample history fills,
        // output ripple is tiny relative to the level.
        let mut synth = Polyphase::new(1);
        let mut out = Vec::new();
        let mut sub = [[0f32; 32]; 2];
        sub[0][0] = 0.1;
        for _ in 0..40 {
            synth.push(&sub, &mut out);
        }
        let tail = &out[out.len() - 320..];
        let mean = tail.iter().sum::<f32>() / tail.len() as f32;
        let ripple = tail.iter().map(|v| (v - mean).abs()).fold(0f32, f32::max);
        assert!(mean.abs() > 0.01, "mean {mean}");
        assert!(ripple < mean.abs() * 0.05, "ripple {ripple} mean {mean}");
    }

    #[test]
    fn layer2_fixture_matches_reference_stats() {
        // Fixture: first 6 frames of an FFmpeg mp2 encode
        // (256 kbit/s stereo 44.1 kHz) of 440 Hz + 3 kHz + 9 kHz
        // tones. FFmpeg's own decode of these frames: peak 0.559,
        // RMS 0.259 over all samples; RMS 0.268 after sample 2000
        // (past the synthesis history fill).
        let data = unhex(include_str!("../tests/fixtures/mp2_multi_6frames.hex"));
        let mut synth = Polyphase::new(2);
        let mut out: Vec<f32> = Vec::new();
        let mut pos = 0;
        let mut frames = 0;
        while pos + 4 <= data.len() {
            let header = parse_frame_header(&data[pos..]).unwrap();
            assert_eq!(header.layer, 2);
            let got = decode_layer2(
                &header,
                &data[pos..pos + header.frame_len],
                &mut synth,
                &mut out,
            )
            .unwrap();
            assert_eq!(got, 1152);
            pos += header.frame_len;
            frames += 1;
        }
        assert_eq!(frames, 6);
        assert_eq!(out.len(), 6 * 1152 * 2);
        let peak = out.iter().map(|v| v.abs()).fold(0f32, f32::max);
        assert!((peak - 0.559).abs() < 0.02, "peak {peak}");
        let tail = &out[2000 * 2..];
        let rms = (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt();
        assert!((rms - 0.268).abs() < 0.01, "rms {rms}");
        // Both channels carry the same tones.
        let (mut l, mut r) = (0f32, 0f32);
        for pair in out.chunks_exact(2) {
            l += pair[0] * pair[0];
            r += pair[1] * pair[1];
        }
        assert!((l / r - 1.0).abs() < 0.01);
    }

    #[test]
    fn layer2_table_selection() {
        let mk = |version, bitrate_kbps, sample_rate, channels| FrameHeader {
            version,
            layer: 2,
            bitrate_kbps,
            sample_rate,
            padding: false,
            channels,
            frame_len: 0,
            samples_per_frame: 1152,
            channel_mode: if channels == 1 { 3 } else { 0 },
            mode_extension: 0,
            crc_protected: false,
            emphasis: 0,
        };
        // Verified against FFmpeg encodes (see l2_table docs).
        assert_eq!(l2_table(&mk(MpegVersion::V1, 256, 44100, 2)), L2Table::B);
        assert_eq!(l2_table(&mk(MpegVersion::V1, 128, 44100, 2)), L2Table::A);
        assert_eq!(l2_table(&mk(MpegVersion::V1, 128, 32000, 2)), L2Table::A);
        assert_eq!(l2_table(&mk(MpegVersion::V1, 192, 48000, 2)), L2Table::A);
        assert_eq!(l2_table(&mk(MpegVersion::V1, 96, 48000, 2)), L2Table::C);
        assert_eq!(l2_table(&mk(MpegVersion::V1, 96, 44100, 2)), L2Table::C);
        assert_eq!(l2_table(&mk(MpegVersion::V1, 64, 32000, 2)), L2Table::D);
        assert_eq!(l2_table(&mk(MpegVersion::V2, 64, 22050, 2)), L2Table::Lsf);
    }

    #[test]
    fn layer1_synthetic_frame() {
        // Hand-built MPEG-1 Layer I mono frame: subband 0 allocated
        // 4 bits/sample (alloc 3), scalefactor index 3 (=1.0),
        // samples alternating max/min codes. Everything else silent.
        // Header: FF FF? sync+MPEG1+LayerI+no CRC = 0xFF 0xFF,
        // bitrate idx 8 (256k L1) rate 44.1k: 0x80, mono: 0xC0.
        let header = parse_frame_header(&[0xFF, 0xFF, 0x80, 0xC0]).unwrap();
        assert_eq!(header.layer, 1);
        assert_eq!(header.channels, 1);
        // Bit-writer for the payload.
        let mut bits: Vec<bool> = Vec::new();
        let mut put = |v: u32, n: u32| {
            for i in (0..n).rev() {
                bits.push((v >> i) & 1 == 1);
            }
        };
        for sb in 0..32 {
            put(if sb == 0 { 3 } else { 0 }, 4);
        }
        put(3, 6); // scalefactor index 3 -> 1.0
        for t in 0..12 {
            put(if t % 2 == 0 { 15 } else { 0 }, 4);
        }
        let mut frame = vec![0u8; header.frame_len];
        frame[0..4].copy_from_slice(&[0xFF, 0xFF, 0x80, 0xC0]);
        for (i, b) in bits.iter().enumerate() {
            if *b {
                frame[4 + i / 8] |= 1 << (7 - i % 8);
            }
        }
        let mut synth = Polyphase::new(1);
        let mut out = Vec::new();
        // Repeat the frame so the filterbank history fills.
        for _ in 0..10 {
            let got = decode_layer1(&header, &frame, &mut synth, &mut out).unwrap();
            assert_eq!(got, 384);
        }
        let tail = &out[out.len() - 384..];
        let rms = (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt();
        // Subband values are +/-14/15 at scalefactor 1.0, so the
        // synthesized tone sits near full scale.
        assert!(rms > 0.3 && rms < 1.5, "rms {rms}");
        assert!(tail.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn layer3_side_info_fixture() {
        // One frame from an FFmpeg/libmp3lame 128 kbit/s joint
        // stereo encode (identical channels, so the MS side
        // channel granules are silent with gain 210).
        let frame = unhex(include_str!("../tests/fixtures/mp3_lame_frame.hex"));
        let header = parse_frame_header(&frame).unwrap();
        assert_eq!(header.layer, 3);
        assert_eq!(header.channel_mode, 1); // joint stereo
        let si = parse_side_info(&header, &frame).unwrap();
        assert_eq!(si.main_data_begin, 114);
        assert_eq!(si.granules.len(), 2);
        let g = si.granules[1][0];
        assert_eq!(g.part2_3_length, 1102);
        assert_eq!(g.big_values, 49);
        assert_eq!(g.global_gain, 136);
        assert!(!g.window_switching);
        assert_eq!(g.table_select, [31, 28, 31]);
        assert_eq!(g.region0_count, 4);
        assert_eq!(g.region1_count, 6);
        assert_eq!(si.granules[0][1].part2_3_length, 0);
        assert_eq!(si.granules[0][1].global_gain, 210);
    }

    #[test]
    fn huffman_engine_sign_and_linbits() {
        // Synthetic table: '0' -> (1,0), '10' -> (15,2), '11' -> (0,0)
        static ENTRIES: &[(u32, u8, i32, i32)] = &[(0, 1, 1, 0), (0b10, 2, 15, 2), (0b11, 2, 0, 0)];
        let table = HuffmanTable {
            entries: ENTRIES,
            linbits: 3,
        };
        // bits: 10 (pair) 101 (linbits=5 -> x=20) 1 (x sign -)
        //       0 (y sign +)  0 (next pair (1,0)) 1 (sign -)
        let bytes = [0b1010_1100u8, 0b1000_0000];
        let mut br = BitReader::new(&bytes);
        assert_eq!(table.decode_pair(&mut br), Some((-20, 2)));
        assert_eq!(table.decode_pair(&mut br), Some((-1, 0)));
        // Quad: '0' -> (1,0,1,0) with signs 1,0
        static QUAD: &[(u32, u8, [i32; 4])] = &[(0, 1, [1, 0, 1, 0]), (1, 1, [0, 0, 0, 0])];
        let bytes = [0b0100_0000u8];
        let mut br = BitReader::new(&bytes);
        assert_eq!(decode_quad(QUAD, &mut br), Some([-1, 0, 1, 0]));
    }

    #[test]
    fn requantize_and_slen() {
        assert_eq!(requantize_l3(0, 210, 0.0), 0.0);
        // is=1, gain 210, no scalefactor -> 1.0
        assert!((requantize_l3(1, 210, 0.0) - 1.0).abs() < 1e-6);
        // is=8 -> 8^(4/3)=16; gain 202 -> 2^-2 -> 4.0
        assert!((requantize_l3(-8, 202, 0.0) + 4.0).abs() < 1e-5);
        // sf_exp 2 -> halves.
        assert!((requantize_l3(1, 210, 2.0) - 0.5).abs() < 1e-6);
        assert_eq!(slen(0), (0, 0));
        assert_eq!(slen(13), (3, 3));
        assert_eq!(slen(15), (4, 3));
    }

    #[test]
    fn alias_reduction_preserves_energy() {
        let mut xr = [0f32; 576];
        for (i, v) in xr.iter_mut().enumerate() {
            *v = ((i * 37 % 101) as f32 - 50.0) / 50.0;
        }
        let before: f32 = xr.iter().map(|v| v * v).sum();
        alias_reduction(&mut xr, 31);
        let after: f32 = xr.iter().map(|v| v * v).sum();
        assert!((after / before - 1.0).abs() < 1e-4, "{before} -> {after}");
    }

    #[test]
    fn imdct_perfect_reconstruction_long() {
        // Forward MDCT (test-side) -> IMDCT granules -> overlap-add
        // must reproduce the input for the long window.
        let pi = std::f64::consts::PI;
        let x: Vec<f64> = (0..36 * 3)
            .map(|i| ((i * 7919) % 1000) as f64 / 500.0 - 1.0)
            .collect();
        let w: Vec<f64> = (0..36)
            .map(|i| (pi / 36.0 * (i as f64 + 0.5)).sin())
            .collect();
        let mut imdct = Imdct::new();
        let mut out = vec![0f64; 36 * 3];
        for block in 0..4 {
            // Subband 0 carries the signal; others silent.
            let seg = &x[block * 18..block * 18 + 36.min(x.len() - block * 18)];
            let mut xr = [0f32; 576];
            for k in 0..18 {
                let mut acc = 0f64;
                for n in 0..36 {
                    let s = if n < seg.len() { seg[n] } else { 0.0 };
                    acc += w[n] * s * (pi / 36.0 * (n as f64 + 9.5) * (2 * k + 1) as f64).cos();
                }
                xr[k] = acc as f32;
            }
            let time = imdct.granule(&xr, 0, false, 2);
            for t in 0..18 {
                out[block * 18 + t] = time[t] as f64;
            }
        }
        // Middle block is fully overlapped on both sides. The
        // IMDCT is the spec's unscaled form, so overlap-add
        // reconstructs at 9x the forward-MDCT input; the 9x is
        // the calibration the requantization gain expects
        // (measured end-to-end against FFmpeg decodes).
        for i in 36..54 {
            assert!(
                (out[i] / 9.0 - x[i]).abs() < 1e-4,
                "i={i} {} vs {}",
                out[i],
                x[i]
            );
        }
    }

    #[test]
    fn imdct_short_and_mixed_run() {
        let mut imdct = Imdct::new();
        let mut xr = [0f32; 576];
        xr[0] = 1.0;
        xr[2 * 18 + 3] = 0.5;
        for (bt, mixed) in [(2, false), (2, true), (1, false), (3, false)] {
            let out = imdct.granule(&xr, bt, mixed, 2);
            assert!(out.iter().all(|v| v.is_finite()));
            assert!(out.iter().any(|v| *v != 0.0));
        }
        // Silence in, silence out (after overlap drains).
        imdct.reset();
        let out = imdct.granule(&[0.0; 576], 0, false, 2);
        assert!(out.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn iso_huffman_pair_and_count1_decode() {
        // Table 1: '1' -> (0,0), '01' + signs -> (1,0) with
        // x sign 1 => (-1,0), '001' -> (0,1), '000' -> (1,1).
        let bytes = [0b1011_0000u8];
        let mut br = BitReader::new(&bytes);
        assert_eq!(decode_huff_pair(1, &mut br), Some((0, 0)));
        assert_eq!(decode_huff_pair(1, &mut br), Some((-1, 0)));
        let bytes = [0b0010_0000u8];
        let mut br = BitReader::new(&bytes);
        // '001' -> (0,1), y sign bit 0.
        assert_eq!(decode_huff_pair(1, &mut br), Some((0, 1)));
        // Table 0 consumes no bits; tables 4/14 are invalid.
        let mut br = BitReader::new(&[0xFF]);
        assert_eq!(decode_huff_pair(0, &mut br), Some((0, 0)));
        assert_eq!(br.bits_read(), 0);
        assert_eq!(decode_huff_pair(4, &mut br), None);
        assert_eq!(decode_huff_pair(14, &mut br), None);
        // Count1 table A: '1' -> (0,0,0,0); '0111' + sign 1
        // -> (-1,0,0,0). Table B: '0000' + four sign bits.
        let bytes = [0b1011_1100u8];
        let mut br = BitReader::new(&bytes);
        assert_eq!(decode_count1(false, &mut br), Some([0, 0, 0, 0]));
        assert_eq!(decode_count1(false, &mut br), Some([-1, 0, 0, 0]));
        let bytes = [0b0000_1010u8];
        let mut br = BitReader::new(&bytes);
        assert_eq!(decode_count1(true, &mut br), Some([-1, 1, -1, 1]));
    }

    fn joint_header(version: MpegVersion, mode_extension: u8) -> FrameHeader {
        FrameHeader {
            version,
            layer: 3,
            bitrate_kbps: 128,
            sample_rate: if version == MpegVersion::V1 {
                44100
            } else {
                22050
            },
            padding: false,
            channels: 2,
            channel_mode: 1,
            mode_extension,
            crc_protected: false,
            emphasis: 0,
            frame_len: 0,
            samples_per_frame: 1152,
        }
    }

    fn channel_with(order: usize, position: u32, slen: u32, value: f32) -> GranuleChannel {
        let mut meta = [LineMeta::default(); 576];
        for m in &mut meta {
            m.order = order;
            m.position = position;
            m.position_slen = slen;
        }
        GranuleChannel {
            xr: [value; 576],
            meta,
            highest_nonzero_order: None,
        }
    }

    #[test]
    fn stereo_ms_and_intensity_positions() {
        let g = GranuleInfo::default();
        // MS only: L=(M+S)/sqrt2, R=(M-S)/sqrt2.
        let header = joint_header(MpegVersion::V1, 0b10);
        let mut left = channel_with(0, 0, 0, 1.0);
        let mut right = channel_with(0, 0, 0, 0.0);
        right.highest_nonzero_order = Some(0);
        stereo_process(&header, &g, &mut left, &mut right);
        assert!((left.xr[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert!((right.xr[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        // MPEG-1 intensity (mode_ext 01), right silent above
        // band 0: position 0 => all right, 6 => all left,
        // 3 => ratio tan(pi/4)=1 => equal split, 7 illegal =>
        // untouched (no MS to fall back to here).
        let header = joint_header(MpegVersion::V1, 0b01);
        for (pos, want_l, want_r) in [(0, 0.0, 1.0), (6, 1.0, 0.0), (3, 0.5, 0.5)] {
            let mut left = channel_with(5, 0, 0, 1.0);
            let mut right = channel_with(5, pos, 3, 0.0);
            right.highest_nonzero_order = Some(0);
            stereo_process(&header, &g, &mut left, &mut right);
            assert!(
                (left.xr[0] - want_l).abs() < 1e-6,
                "pos {pos} L {}",
                left.xr[0]
            );
            assert!(
                (right.xr[0] - want_r).abs() < 1e-6,
                "pos {pos} R {}",
                right.xr[0]
            );
        }
        let mut left = channel_with(5, 0, 0, 1.0);
        let mut right = channel_with(5, 7, 3, 0.25);
        right.highest_nonzero_order = Some(0);
        stereo_process(&header, &g, &mut left, &mut right);
        assert_eq!((left.xr[0], right.xr[0]), (1.0, 0.25));
        // LSF intensity: position 0 => L=R; even p scales R by
        // step^(p/2), odd p scales L by step^((p+1)/2), with
        // step 2^-1/2 when scalefac_compress is even. The
        // illegal position is the all-ones slen value.
        let header = joint_header(MpegVersion::V2, 0b01);
        let step = 2f32.powf(-0.5);
        for (pos, want_l, want_r) in [(0, 1.0, 1.0), (2, 1.0, step), (1, step, 1.0)] {
            let mut left = channel_with(5, 0, 0, 1.0);
            let mut right = channel_with(5, pos, 3, 0.0);
            right.highest_nonzero_order = Some(0);
            stereo_process(&header, &g, &mut left, &mut right);
            assert!(
                (left.xr[0] - want_l).abs() < 1e-6,
                "lsf pos {pos} L {}",
                left.xr[0]
            );
            assert!(
                (right.xr[0] - want_r).abs() < 1e-6,
                "lsf pos {pos} R {}",
                right.xr[0]
            );
        }
        let mut left = channel_with(5, 0, 0, 1.0);
        let mut right = channel_with(5, 7, 3, 0.25);
        right.highest_nonzero_order = Some(0);
        stereo_process(&header, &g, &mut left, &mut right);
        assert_eq!((left.xr[0], right.xr[0]), (1.0, 0.25));
    }
}
