//! HE-AAC v2 Parametric Stereo (`ps_data`, ISO/IEC
//! 14496-3 §8.6), carried as extension id 2 inside the
//! SBR extension container (see [`crate::aac_sbr`]).
//!
//! Stage 1 (this module's parser): the PS header
//! (`enable_iid`/`iid_mode`, `enable_icc`/`icc_mode`,
//! `enable_ext`; modes 0..=5 select 10/20/34 parameter
//! bands, IID modes 3..=5 use the fine IID quantizer,
//! modes 6/7 are reserved and rejected by name), the
//! envelope framing (`frame_class` 0 = fixed borders with
//! 0/1/2/4 envelopes, 1 = transmitted 5-bit borders with
//! 1/2/3/4 envelopes over the 32 QMF slots), IID and ICC
//! parameter Huffman decoding (frequency- and time-delta
//! books, coarse and fine IID), and the `enable_ext`
//! extension area with the IPD/OPD element (extension id
//! 0: `enable_ipdopd`, per-envelope IPD then OPD
//! Huffman data, values modulo 8, one reserved bit).
//! Unknown PS extension ids have no length field of
//! their own in the syntax, so they are recorded and the
//! rest of the extension area is skipped, never
//! misparsed as further elements.
//!
//! Parameter state carries across frames exactly as the
//! syntax requires: a headerless payload reuses the
//! previous header, time-delta coding references the
//! previous envelope (the previous frame's last envelope
//! for envelope 0, zero parameters before the first
//! frame), disabled IID/ICC decode as zero parameters,
//! and a frame whose envelopes end before QMF slot 31
//! (including the zero-envelope fixed frame) gets a
//! final effective envelope copying the last transmitted
//! (or previous) parameters, so consumers always see
//! borders covering `[-1, 31]`. [`PsDecoded::num_env`]
//! keeps the transmitted count distinct from the
//! effective envelope count.
//!
//! Table provenance: the ten Huffman codebooks below are
//! the normative ISO/IEC 14496-3 PS tables, required
//! verbatim for interoperability (same situation as
//! [`crate::aac_sbr`]'s SBR books); they were transcribed
//! from published table listings and are validated
//! structurally by the tests (complete prefix codes,
//! Kraft sum exactly 1, zero-delta codewords).
//!
//! Stage 2 ([`PsSynthesizer`]): stereo reconstruction
//! from the mono SBR QMF slots (32 slots x 64 bands, as
//! assembled by [`crate::aac_sbr::SbrHfGenerator`]).
//! IID/ICC/IPD/OPD parameters are dequantized with the
//! normative tables, interpolated across parameter-band
//! centres onto the 64 QMF bands and across envelope
//! borders over time, and applied as an
//! energy/coherence-exact 2x2 mixing matrix per band
//! over the mono signal and a decorrelated copy of it,
//! followed by IPD/OPD phase rotations and 64-band QMF
//! synthesis per channel. The decorrelator is a
//! per-band fractional-delay-style tap pair (band-
//! dependent delay of 2..=5 QMF slots plus a phase-
//! rotated second tap), which decorrelates broadband
//! content while preserving band energy for
//! noise-like input.
//!
//! Honest limits of the synthesis stage: this is not
//! the normative hybrid filterbank (the lower QMF bands
//! are not split into sub-subbands; parameter-band
//! centres are interpolated onto QMF bands instead),
//! not the normative allpass decorrelator chain, and
//! not bit-exact against a reference decoder. Transient
//! handling in the decorrelator is likewise absent, so
//! sharp attacks can smear by the decorrelator delay
//! in the decorrelated component. What is proven
//! numerically on synthetic slots: IID energy ratios,
//! ICC correlation (coherent / uncorrelated /
//! anti-correlated), IPD phase direction, silence in
//! gives silence out, and long sequences stay finite.
//!
//! Fixture provenance: no HE-AAC v2 encoder is available
//! on the build VM (ffmpeg's native AAC encoder is
//! LC-only), so tests use synthetic spec-syntax
//! bitstreams built by a test writer. A real
//! encoder-produced HE-AAC v2 fixture is still owed
//! before parameter decoding can be cross-checked
//! against an encoder.

use crate::decoder::{DecodeError, DecodeResult};

/// SBR extension-container id for Parametric Stereo.
pub const SBR_EXTENSION_PS: u8 = 2;
/// PS extension id for IPD/OPD data.
pub const PS_EXTENSION_IPDOPD: u8 = 0;

/// Parameter-band counts for IID/ICC modes 0..=5.
const NR_IIDICC_PAR: [usize; 6] = [10, 20, 34, 10, 20, 34];
/// Parameter-band counts for IPD/OPD by IID mode 0..=5.
const NR_IPDOPD_PAR: [usize; 6] = [5, 11, 17, 5, 11, 17];
/// Transmitted envelope counts by `frame_class` and the
/// 2-bit count index.
const NUM_ENV: [[usize; 4]; 2] = [[0, 1, 2, 4], [1, 2, 3, 4]];

/// Parsed PS header. `iid_mode`/`icc_mode` are present
/// only when the corresponding tool is enabled; the mode
/// selects the parameter-band count (and, for IID modes
/// 3..=5, the fine quantizer; ICC modes 3..=5 select
/// mixing mode B at synthesis time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PsHeader {
    pub enable_iid: bool,
    pub iid_mode: Option<u8>,
    pub enable_icc: bool,
    pub icc_mode: Option<u8>,
    pub enable_ext: bool,
}

impl PsHeader {
    /// IID parameter bands (20 when IID is disabled and
    /// no previous mode is known; the values are zero).
    pub fn nr_iid_par(&self) -> usize {
        self.iid_mode
            .map_or(20, |m| NR_IIDICC_PAR[m.min(5) as usize])
    }
    /// ICC parameter bands (20 when ICC is disabled).
    pub fn nr_icc_par(&self) -> usize {
        self.icc_mode
            .map_or(20, |m| NR_IIDICC_PAR[m.min(5) as usize])
    }
    /// IPD/OPD parameter bands, keyed to the IID mode
    /// (11 when IID is disabled).
    pub fn nr_ipdopd_par(&self) -> usize {
        self.iid_mode
            .map_or(11, |m| NR_IPDOPD_PAR[m.min(5) as usize])
    }
    /// True for IID modes 3..=5 (fine IID quantization,
    /// indices -15..=15 instead of -7..=7).
    pub fn iid_fine(&self) -> bool {
        self.iid_mode.is_some_and(|m| m > 2)
    }
    /// True for ICC modes 3..=5 (mixing mode B).
    pub fn icc_mixing_b(&self) -> bool {
        self.icc_mode.is_some_and(|m| m > 2)
    }
}

/// One decoded `ps_data` element. Parameter vectors are
/// per effective envelope (see module docs): `iid`/`icc`
/// hold quantized indices (IID -7..=7 coarse or -15..=15
/// fine, ICC 0..=7), `ipd`/`opd` hold phase indices
/// 0..=7 (steps of pi/4) and are all-zero when
/// `enable_ipdopd` is false. `borders` has one more
/// entry than the envelope count, starts at -1 and ends
/// at 31; envelope `e` covers QMF slots
/// `borders[e] + 1 ..= borders[e + 1]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PsDecoded {
    pub header: PsHeader,
    /// True when this payload carried its own header.
    pub header_present: bool,
    pub frame_class: u8,
    /// Transmitted envelope count (0..=4), before the
    /// effective-envelope fix-up.
    pub num_env: usize,
    pub borders: Vec<i16>,
    pub iid: Vec<Vec<i8>>,
    pub icc: Vec<Vec<i8>>,
    pub enable_ipdopd: bool,
    pub ipd: Vec<Vec<u8>>,
    pub opd: Vec<Vec<u8>>,
    /// PS extension ids seen in the extension area, in
    /// order (0 = IPD/OPD; anything else was skipped).
    pub extension_ids: Vec<u8>,
    /// Bits of `ps_data` consumed (extension area
    /// included, container padding excluded).
    pub bits_consumed: usize,
}

impl PsDecoded {
    /// Effective envelope count (`borders.len() - 1`).
    pub fn num_effective_env(&self) -> usize {
        self.borders.len().saturating_sub(1)
    }
    /// State to carry into the next frame's parse.
    pub fn prev_state(&self) -> PsPrevState {
        PsPrevState {
            header: self.header,
            iid: self.iid.last().cloned().unwrap_or_default(),
            icc: self.icc.last().cloned().unwrap_or_default(),
            ipd: self.ipd.last().cloned().unwrap_or_default(),
            opd: self.opd.last().cloned().unwrap_or_default(),
        }
    }
}

/// Cross-frame PS state: the header in force and the
/// last effective envelope's parameters (the time-delta
/// reference for the next frame's first envelope).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PsPrevState {
    pub header: PsHeader,
    pub iid: Vec<i8>,
    pub icc: Vec<i8>,
    pub ipd: Vec<u8>,
    pub opd: Vec<u8>,
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    end: usize,
}

impl<'a> Bits<'a> {
    fn get(&mut self, n: usize) -> DecodeResult<u32> {
        if self.pos > self.end || self.end - self.pos < n {
            return Err(DecodeError::Invalid("AAC PS data truncated".into()));
        }
        let mut value = 0u32;
        for _ in 0..n {
            let byte = self.data[self.pos / 8];
            let bit = (byte >> (7 - (self.pos % 8))) & 1;
            value = (value << 1) | bit as u32;
            self.pos += 1;
        }
        Ok(value)
    }
    fn flag(&mut self) -> DecodeResult<bool> {
        Ok(self.get(1)? != 0)
    }
}

/// One normative PS Huffman codebook: entry `i` codes
/// the delta `i - lav` (IPD/OPD books have `lav` 0 and
/// code the delta modulo 8 directly).
struct HuffBook {
    codes: &'static [u32],
    bits: &'static [u8],
    lav: i16,
}

const IID_DF_FINE: HuffBook = HuffBook {
    lav: 30,
    bits: &[
        18, 18, 18, 18, 18, 18, 18, 18, 18, 17, 18, 17, 17, 16, 16, 15, 14, 14, 13, 12, 12, 11, 10,
        10, 8, 7, 6, 5, 4, 3, 1, 3, 4, 5, 6, 7, 8, 9, 10, 11, 11, 12, 13, 14, 14, 15, 16, 16, 17,
        17, 18, 17, 18, 18, 18, 18, 18, 18, 18, 18, 18,
    ],
    codes: &[
        0x01feb4, 0x01feb5, 0x01fd76, 0x01fd77, 0x01fd74, 0x01fd75, 0x01fe8a, 0x01fe8b, 0x01fe88,
        0x00fe80, 0x01feb6, 0x00fe82, 0x00feb8, 0x007f42, 0x007fae, 0x003faf, 0x001fd1, 0x001fe9,
        0x000fe9, 0x0007ea, 0x0007fb, 0x0003fb, 0x0001fb, 0x0001ff, 0x00007c, 0x00003c, 0x00001c,
        0x00000c, 0x000000, 0x000001, 0x000001, 0x000002, 0x000001, 0x00000d, 0x00001d, 0x00003d,
        0x00007d, 0x0000fc, 0x0001fc, 0x0003fc, 0x0003f4, 0x0007eb, 0x000fea, 0x001fea, 0x001fd6,
        0x003fd0, 0x007faf, 0x007f43, 0x00feb9, 0x00fe83, 0x01feb7, 0x00fe81, 0x01fe89, 0x01fe8e,
        0x01fe8f, 0x01fe8c, 0x01fe8d, 0x01feb2, 0x01feb3, 0x01feb0, 0x01feb1,
    ],
};
const IID_DT_FINE: HuffBook = HuffBook {
    lav: 30,
    bits: &[
        16, 16, 16, 16, 16, 16, 16, 16, 16, 15, 15, 15, 15, 15, 15, 14, 14, 13, 13, 13, 12, 12, 11,
        10, 9, 9, 7, 6, 5, 3, 1, 2, 5, 6, 7, 8, 9, 10, 11, 11, 12, 12, 13, 13, 14, 14, 15, 15, 15,
        15, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16,
    ],
    codes: &[
        0x004ed4, 0x004ed5, 0x004ece, 0x004ecf, 0x004ecc, 0x004ed6, 0x004ed8, 0x004f46, 0x004f60,
        0x002718, 0x002719, 0x002764, 0x002765, 0x00276d, 0x0027b1, 0x0013b7, 0x0013d6, 0x0009c7,
        0x0009e9, 0x0009ed, 0x0004ee, 0x0004f7, 0x000278, 0x000139, 0x00009a, 0x00009f, 0x000020,
        0x000011, 0x00000a, 0x000003, 0x000001, 0x000000, 0x00000b, 0x000012, 0x000021, 0x00004c,
        0x00009b, 0x00013a, 0x000279, 0x000270, 0x0004ef, 0x0004e2, 0x0009ea, 0x0009d8, 0x0013d7,
        0x0013d0, 0x0027b2, 0x0027a2, 0x00271a, 0x00271b, 0x004f66, 0x004f67, 0x004f61, 0x004f47,
        0x004ed9, 0x004ed7, 0x004ecd, 0x004ed2, 0x004ed3, 0x004ed0, 0x004ed1,
    ],
};
const IID_DF_COARSE: HuffBook = HuffBook {
    lav: 14,
    bits: &[
        17, 17, 17, 17, 16, 15, 13, 10, 9, 7, 6, 5, 4, 3, 1, 3, 4, 5, 6, 6, 8, 11, 13, 14, 14, 15,
        17, 18, 18,
    ],
    codes: &[
        0x01fffb, 0x01fffc, 0x01fffd, 0x01fffa, 0x00fffc, 0x007ffc, 0x001ffd, 0x0003fe, 0x0001fe,
        0x00007e, 0x00003c, 0x00001d, 0x00000d, 0x000005, 0x000000, 0x000004, 0x00000c, 0x00001c,
        0x00003d, 0x00003e, 0x0000fe, 0x0007fe, 0x001ffc, 0x003ffc, 0x003ffd, 0x007ffd, 0x01fffe,
        0x03fffe, 0x03ffff,
    ],
};
const IID_DT_COARSE: HuffBook = HuffBook {
    lav: 14,
    bits: &[
        19, 19, 19, 20, 20, 20, 17, 15, 12, 10, 8, 6, 4, 2, 1, 3, 5, 7, 9, 11, 13, 14, 17, 19, 20,
        20, 20, 20, 20,
    ],
    codes: &[
        0x07fff9, 0x07fffa, 0x07fffb, 0x0ffff8, 0x0ffff9, 0x0ffffa, 0x01fffd, 0x007ffe, 0x000ffe,
        0x0003fe, 0x0000fe, 0x00003e, 0x00000e, 0x000002, 0x000000, 0x000006, 0x00001e, 0x00007e,
        0x0001fe, 0x0007fe, 0x001ffe, 0x003ffe, 0x01fffc, 0x07fff8, 0x0ffffb, 0x0ffffc, 0x0ffffd,
        0x0ffffe, 0x0fffff,
    ],
};
const ICC_DF: HuffBook = HuffBook {
    lav: 7,
    bits: &[14, 14, 12, 10, 7, 5, 3, 1, 2, 4, 6, 8, 9, 11, 13],
    codes: &[
        0x3fff, 0x3ffe, 0x0ffe, 0x03fe, 0x007e, 0x001e, 0x0006, 0x0000, 0x0002, 0x000e, 0x003e,
        0x00fe, 0x01fe, 0x07fe, 0x1ffe,
    ],
};
const ICC_DT: HuffBook = HuffBook {
    lav: 7,
    bits: &[14, 13, 11, 9, 7, 5, 3, 1, 2, 4, 6, 8, 10, 12, 14],
    codes: &[
        0x3ffe, 0x1ffe, 0x07fe, 0x01fe, 0x007e, 0x001e, 0x0006, 0x0000, 0x0002, 0x000e, 0x003e,
        0x00fe, 0x03fe, 0x0ffe, 0x3fff,
    ],
};
const IPD_DF: HuffBook = HuffBook {
    lav: 0,
    bits: &[1, 3, 4, 4, 4, 4, 4, 4],
    codes: &[0x01, 0x00, 0x06, 0x04, 0x02, 0x03, 0x05, 0x07],
};
const IPD_DT: HuffBook = HuffBook {
    lav: 0,
    bits: &[1, 3, 4, 5, 5, 4, 4, 3],
    codes: &[0x01, 0x02, 0x02, 0x03, 0x02, 0x00, 0x03, 0x03],
};
const OPD_DF: HuffBook = HuffBook {
    lav: 0,
    bits: &[1, 3, 4, 4, 5, 5, 4, 3],
    codes: &[0x01, 0x01, 0x06, 0x04, 0x0f, 0x0e, 0x05, 0x00],
};
const OPD_DT: HuffBook = HuffBook {
    lav: 0,
    bits: &[1, 3, 4, 5, 5, 4, 4, 3],
    codes: &[0x01, 0x02, 0x01, 0x07, 0x06, 0x00, 0x02, 0x03],
};

/// All PS Huffman books, for structural validation.
/// IID dequantization, coarse quantizer: amplitude
/// ratio L/R for indices -7..=7 (normative table).
const IID_RATIO_COARSE: [f32; 15] = [
    0.05623413251903,
    0.12589254117942,
    0.19952623149689,
    0.31622776601684,
    0.44668359215096,
    0.63095734448019,
    0.79432823472428,
    1.0,
    1.25892541179417,
    1.58489319246111,
    2.23872113856834,
    3.16227766016838,
    5.01187233627272,
    7.94328234724282,
    17.7827941003892,
];
/// IID dequantization, fine quantizer: amplitude ratio
/// L/R for indices -15..=15 (normative table).
const IID_RATIO_FINE: [f32; 31] = [
    0.00316227766017,
    0.00562341325190,
    0.01,
    0.01778279410039,
    0.03162277660168,
    0.05623413251903,
    0.07943282347243,
    0.11220184543020,
    0.15848931924611,
    0.22387211385683,
    0.31622776601684,
    0.39810717055350,
    0.50118723362727,
    0.63095734448019,
    0.79432823472428,
    1.0,
    1.25892541179417,
    1.58489319246111,
    1.99526231496888,
    2.51188643150958,
    3.16227766016838,
    4.46683592150963,
    6.30957344480193,
    8.91250938133745,
    12.5892541179417,
    17.7827941003892,
    31.6227766016838,
    56.2341325190349,
    100.0,
    177.827941003892,
    316.227766016837,
];
/// ICC inverse quantization: inter-channel coherence
/// for indices 0..=7 (normative table). Index 0 is
/// fully coherent, 5 is uncorrelated, 7 anti-correlated.
const ICC_INVQ: [f32; 8] = [1.0, 0.937, 0.84118, 0.60092, 0.36764, 0.0, -0.589, -1.0];

/// Dequantized IID amplitude ratio L/R for a quantized
/// index (clamped to the quantizer's range).
pub fn ps_iid_ratio(index: i8, fine: bool) -> f32 {
    if fine {
        IID_RATIO_FINE[(index.clamp(-15, 15) + 15) as usize]
    } else {
        IID_RATIO_COARSE[(index.clamp(-7, 7) + 7) as usize]
    }
}

/// Dequantized ICC coherence for a quantized index
/// (clamped to 0..=7).
pub fn ps_icc_value(index: i8) -> f32 {
    ICC_INVQ[index.clamp(0, 7) as usize]
}

/// Parameter-band centres in QMF-band units, for
/// interpolating parameters onto the 64 QMF bands.
/// The 10/20-band centres follow the normative band
/// grouping (four parameter bands inside QMF band 0,
/// two inside band 1, then widening groups); the
/// 34-band and IPD/OPD centres are log-spaced over the
/// same range. This replaces the normative hybrid
/// filterbank's sub-subband resolution at low
/// frequencies with interpolation (see module docs).
fn param_centers(count: usize) -> Vec<f32> {
    match count {
        10 => vec![0.125, 0.375, 1.0, 2.875, 5.0, 7.0, 8.0, 11.25, 18.25, 39.25],
        20 => vec![
            0.0625, 0.1875, 0.3125, 0.4375, 0.75, 1.25, 2.5, 3.25, 3.75, 4.5, 5.5, 6.5, 7.5, 8.5,
            10.0, 12.5, 16.0, 20.5, 29.0, 49.5,
        ],
        _ => {
            // Log-spaced centres; the low end tracks the
            // count so denser modes resolve lower bands.
            let lo = match count {
                5 => 0.25,
                11 => 0.125,
                17 => 0.0625,
                _ => 0.04,
            };
            let hi = 49.5f32;
            (0..count)
                .map(|i| {
                    if count == 1 {
                        lo
                    } else {
                        lo * (hi / lo).powf(i as f32 / (count - 1) as f32)
                    }
                })
                .collect()
        }
    }
}

/// Interpolate per-parameter-band values onto the 64
/// QMF bands (linear in log-frequency between band
/// centres, clamped outside).
fn interpolate_bands(values: &[f32], centers: &[f32]) -> [f32; 64] {
    let mut out = [0.0f32; 64];
    let n = values.len().min(centers.len());
    if n == 0 {
        return out;
    }
    let (values, centers) = (&values[..n], &centers[..n]);
    let log_centers: Vec<f32> = centers.iter().map(|c| (c + 0.5).log2()).collect();
    for (k, slot) in out.iter_mut().enumerate() {
        let x = (k as f32 + 0.5).log2();
        *slot = if x <= log_centers[0] {
            values[0]
        } else if x >= *log_centers.last().unwrap() {
            *values.last().unwrap()
        } else {
            let hi = log_centers.partition_point(|&c| c < x);
            let (x0, x1) = (log_centers[hi - 1], log_centers[hi]);
            let t = (x - x0) / (x1 - x0);
            values[hi - 1] + t * (values[hi] - values[hi - 1])
        };
    }
    out
}

/// Per-QMF-band synthesis parameters for one envelope:
/// log IID ratio, mixing half-angle
/// `0.5 * acos(ICC)`, and IPD/OPD unit vectors.
#[derive(Clone, Debug)]
struct BandParams {
    log_ratio: [f32; 64],
    alpha: [f32; 64],
    ipd: [(f32, f32); 64],
    opd: [(f32, f32); 64],
}

impl BandParams {
    fn from_envelope(ps: &PsDecoded, env: usize) -> Self {
        let fine = ps.header.iid_fine();
        let log_ratios: Vec<f32> = ps.iid[env]
            .iter()
            .map(|&i| ps_iid_ratio(i, fine).ln())
            .collect();
        let alphas: Vec<f32> = ps.icc[env]
            .iter()
            .map(|&i| 0.5 * ps_icc_value(i).clamp(-1.0, 1.0).acos())
            .collect();
        let phase_vec = |indices: &[u8]| -> [(f32, f32); 64] {
            if !ps.enable_ipdopd {
                return [(1.0, 0.0); 64];
            }
            let cos: Vec<f32> = indices
                .iter()
                .map(|&i| (i as f32 * std::f32::consts::FRAC_PI_4).cos())
                .collect();
            let sin: Vec<f32> = indices
                .iter()
                .map(|&i| (i as f32 * std::f32::consts::FRAC_PI_4).sin())
                .collect();
            let centers = param_centers(indices.len());
            let cos_bands = interpolate_bands(&cos, &centers);
            let sin_bands = interpolate_bands(&sin, &centers);
            let mut out = [(1.0f32, 0.0f32); 64];
            for k in 0..64 {
                let (c, s) = (cos_bands[k], sin_bands[k]);
                let mag = (c * c + s * s).sqrt();
                if mag > 1e-6 {
                    out[k] = (c / mag, s / mag);
                }
            }
            out
        };
        Self {
            log_ratio: interpolate_bands(&log_ratios, &param_centers(log_ratios.len())),
            alpha: interpolate_bands(&alphas, &param_centers(alphas.len())),
            ipd: phase_vec(&ps.ipd[env]),
            opd: phase_vec(&ps.opd[env]),
        }
    }

    fn lerp(&self, other: &Self, t: f32) -> Self {
        let mut out = self.clone();
        for k in 0..64 {
            out.log_ratio[k] = self.log_ratio[k] + t * (other.log_ratio[k] - self.log_ratio[k]);
            out.alpha[k] = self.alpha[k] + t * (other.alpha[k] - self.alpha[k]);
            for (dst, a, b) in [
                (&mut out.ipd[k], self.ipd[k], other.ipd[k]),
                (&mut out.opd[k], self.opd[k], other.opd[k]),
            ] {
                let c = a.0 + t * (b.0 - a.0);
                let s = a.1 + t * (b.1 - a.1);
                let mag = (c * c + s * s).sqrt();
                *dst = if mag > 1e-6 { (c / mag, s / mag) } else { b };
            }
        }
        out
    }
}

/// One frame of PS synthesis output: 2048 PCM samples
/// per channel and the 32 stereo QMF slots they were
/// synthesized from, for inspection and numeric proof.
#[derive(Clone, Debug, PartialEq)]
pub struct PsFrame {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub left_slots: Vec<[crate::aac_sbr::SbrQmfSample; 64]>,
    pub right_slots: Vec<[crate::aac_sbr::SbrQmfSample; 64]>,
}

/// Stateful Parametric Stereo synthesizer: decorrelator
/// history, per-channel QMF synthesis state, and the
/// previous envelope's band parameters for interpolation
/// across envelope borders. See the module docs for
/// what this is and is not (no hybrid filterbank, no
/// normative allpass decorrelator, not bit-exact).
#[derive(Clone, Debug)]
pub struct PsSynthesizer {
    /// Recent mono slots, oldest first (up to 8, the
    /// decorrelator's longest tap reach).
    history: Vec<[crate::aac_sbr::SbrQmfSample; 64]>,
    synth_left: crate::aac_sbr::SbrQmfSynthesis,
    synth_right: crate::aac_sbr::SbrQmfSynthesis,
    prev_params: Option<BandParams>,
}

impl Default for PsSynthesizer {
    fn default() -> Self {
        Self::new()
    }
}

impl PsSynthesizer {
    pub fn new() -> Self {
        Self {
            history: Vec::new(),
            synth_left: crate::aac_sbr::SbrQmfSynthesis::new(),
            synth_right: crate::aac_sbr::SbrQmfSynthesis::new(),
            prev_params: None,
        }
    }

    /// Clear all decorrelator, synthesis and parameter
    /// interpolation state.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Decorrelated copy of one mono slot: per band, a
    /// phase-rotated delayed tap (2..=5 slots, band-
    /// dependent) plus a half-weight second tap two
    /// slots further back, energy-normalized for
    /// noise-like input.
    fn decorrelate(
        &self,
        _slot: &[crate::aac_sbr::SbrQmfSample; 64],
    ) -> [crate::aac_sbr::SbrQmfSample; 64] {
        let mut out = [crate::aac_sbr::SbrQmfSample::default(); 64];
        let rotate = |s: crate::aac_sbr::SbrQmfSample, theta: f32| {
            let (c, sn) = (theta.cos(), theta.sin());
            crate::aac_sbr::SbrQmfSample {
                re: s.re * c - s.im * sn,
                im: s.re * sn + s.im * c,
            }
        };
        for (k, dst) in out.iter_mut().enumerate() {
            let delay = 2 + (k * 5) % 4;
            let tap = |back: usize| {
                if self.history.len() >= back {
                    self.history[self.history.len() - back][k]
                } else {
                    crate::aac_sbr::SbrQmfSample::default()
                }
            };
            let theta = 0.7 + k as f32 * 0.37;
            let a = rotate(tap(delay), theta);
            let b = rotate(tap(delay + 2), -theta);
            let norm = 1.0 / 1.25f32.sqrt();
            *dst = crate::aac_sbr::SbrQmfSample {
                re: (a.re + 0.5 * b.re) * norm,
                im: (a.im + 0.5 * b.im) * norm,
            };
        }
        out
    }

    fn push_history(&mut self, slot: &[crate::aac_sbr::SbrQmfSample; 64]) {
        self.history.push(*slot);
        if self.history.len() > 8 {
            self.history.remove(0);
        }
    }

    fn finish(
        &mut self,
        left_slots: Vec<[crate::aac_sbr::SbrQmfSample; 64]>,
        right_slots: Vec<[crate::aac_sbr::SbrQmfSample; 64]>,
    ) -> PsFrame {
        let mut left = Vec::with_capacity(2048);
        let mut right = Vec::with_capacity(2048);
        for slot in &left_slots {
            left.extend_from_slice(&self.synth_left.process(slot));
        }
        for slot in &right_slots {
            right.extend_from_slice(&self.synth_right.process(slot));
        }
        PsFrame {
            left,
            right,
            left_slots,
            right_slots,
        }
    }

    fn validate_slots(slots: &[[crate::aac_sbr::SbrQmfSample; 64]]) -> DecodeResult<()> {
        if slots.len() != 32 {
            return Err(DecodeError::Invalid(format!(
                "AAC PS synthesis needs 32 QMF slots, got {}",
                slots.len()
            )));
        }
        if slots
            .iter()
            .flatten()
            .any(|s| !s.re.is_finite() || !s.im.is_finite())
        {
            return Err(DecodeError::Invalid(
                "AAC PS QMF slots are not finite".into(),
            ));
        }
        Ok(())
    }

    /// Reconstruct stereo from 32 mono QMF slots and
    /// one decoded `ps_data` element. Parameters
    /// interpolate from the previous envelope (the
    /// previous frame's last, or this frame's first on
    /// the first frame) to each envelope's target across
    /// its slots.
    pub fn process_frame(
        &mut self,
        slots: &[[crate::aac_sbr::SbrQmfSample; 64]],
        ps: &PsDecoded,
    ) -> DecodeResult<PsFrame> {
        Self::validate_slots(slots)?;
        let envs = ps.num_effective_env();
        if envs == 0
            || ps.borders.first() != Some(&-1)
            || ps.borders.last() != Some(&31)
            || ps.iid.len() != envs
            || ps.icc.len() != envs
            || ps.ipd.len() != envs
            || ps.opd.len() != envs
            || ps.iid.iter().any(|v| v.len() != ps.header.nr_iid_par())
            || ps.icc.iter().any(|v| v.len() != ps.header.nr_icc_par())
            || ps.ipd.iter().any(|v| v.len() != ps.header.nr_ipdopd_par())
            || ps.opd.iter().any(|v| v.len() != ps.header.nr_ipdopd_par())
            || ps.borders.iter().any(|b| !(-1..=31).contains(b))
            || ps.borders.windows(2).any(|w| w[1] < w[0])
        {
            return Err(DecodeError::Invalid(
                "AAC PS parameter shape mismatch".into(),
            ));
        }
        let targets: Vec<BandParams> = (0..envs)
            .map(|env| BandParams::from_envelope(ps, env))
            .collect();
        let mut prev = self
            .prev_params
            .clone()
            .unwrap_or_else(|| targets[0].clone());
        let mut left_slots = Vec::with_capacity(32);
        let mut right_slots = Vec::with_capacity(32);
        for env in 0..envs {
            let start = (ps.borders[env] + 1).max(0) as usize;
            let end = (ps.borders[env + 1] + 1).max(0) as usize;
            if end <= start {
                // Zero-length envelope: parameters jump.
                prev = targets[env].clone();
                continue;
            }
            for slot_idx in start..end.min(32) {
                let t = (slot_idx - start + 1) as f32 / (end - start) as f32;
                let params = prev.lerp(&targets[env], t);
                let mono = &slots[slot_idx];
                let decorr = self.decorrelate(mono);
                let mut left = [crate::aac_sbr::SbrQmfSample::default(); 64];
                let mut right = [crate::aac_sbr::SbrQmfSample::default(); 64];
                for k in 0..64 {
                    // Energy/coherence-exact mixing: with
                    // mono energy the channel average,
                    // gL^2 = 2c^2/(1+c^2), gR^2 =
                    // 2/(1+c^2) for IID ratio c, and the
                    // unit rows (cos a, sin a) /
                    // (cos a, -sin a) over (mono,
                    // decorrelated) have dot product
                    // cos(2a) = ICC.
                    let c = params.log_ratio[k].exp();
                    let g_right = std::f32::consts::SQRT_2 / (1.0 + c * c).sqrt();
                    let g_left = c * g_right;
                    let (cos_a, sin_a) = (params.alpha[k].cos(), params.alpha[k].sin());
                    let m = mono[k];
                    let d = decorr[k];
                    let mut l = crate::aac_sbr::SbrQmfSample {
                        re: g_left * (cos_a * m.re + sin_a * d.re),
                        im: g_left * (cos_a * m.im + sin_a * d.im),
                    };
                    let mut r = crate::aac_sbr::SbrQmfSample {
                        re: g_right * (cos_a * m.re - sin_a * d.re),
                        im: g_right * (cos_a * m.im - sin_a * d.im),
                    };
                    // IPD/OPD: L rotates by OPD + IPD/2,
                    // R by OPD - IPD/2 (unit-vector
                    // arithmetic; half-angle via the
                    // normalized (1 + v) direction).
                    if ps.enable_ipdopd {
                        let half = |v: (f32, f32)| {
                            let (c, s) = (1.0 + v.0, v.1);
                            let mag = (c * c + s * s).sqrt();
                            if mag > 1e-6 {
                                (c / mag, s / mag)
                            } else {
                                (0.0, 1.0)
                            }
                        };
                        let mul = |s: crate::aac_sbr::SbrQmfSample, v: (f32, f32)| {
                            crate::aac_sbr::SbrQmfSample {
                                re: s.re * v.0 - s.im * v.1,
                                im: s.re * v.1 + s.im * v.0,
                            }
                        };
                        let ipd_half = half(params.ipd[k]);
                        let ipd_half_conj = (ipd_half.0, -ipd_half.1);
                        l = mul(mul(l, params.opd[k]), ipd_half);
                        r = mul(mul(r, params.opd[k]), ipd_half_conj);
                    }
                    left[k] = l;
                    right[k] = r;
                }
                left_slots.push(left);
                right_slots.push(right);
                self.push_history(mono);
            }
            prev = targets[env].clone();
        }
        self.prev_params = Some(prev);
        Ok(self.finish(left_slots, right_slots))
    }

    /// Dual-mono concealment: the mono slots to both
    /// channels through the same synthesis state (used
    /// when a frame's PS element is missing or malformed
    /// and no previous parameters exist). Decorrelator
    /// history still advances so a later PS frame
    /// decorrelates against real mono content.
    pub fn process_dual_mono(
        &mut self,
        slots: &[[crate::aac_sbr::SbrQmfSample; 64]],
    ) -> DecodeResult<PsFrame> {
        Self::validate_slots(slots)?;
        for slot in slots {
            self.push_history(slot);
        }
        Ok(self.finish(slots.to_vec(), slots.to_vec()))
    }
}

#[cfg(test)]
const ALL_BOOKS: [&HuffBook; 10] = [
    &IID_DF_FINE,
    &IID_DT_FINE,
    &IID_DF_COARSE,
    &IID_DT_COARSE,
    &ICC_DF,
    &ICC_DT,
    &IPD_DF,
    &IPD_DT,
    &OPD_DF,
    &OPD_DT,
];

fn huff_dec(bits: &mut Bits, book: &HuffBook) -> DecodeResult<i16> {
    let mut code: u32 = 0;
    for len in 1..=20u8 {
        code = (code << 1) | bits.get(1)?;
        for (i, (&c, &b)) in book.codes.iter().zip(book.bits).enumerate() {
            if b == len && c == code {
                return Ok(i as i16 - book.lav);
            }
        }
    }
    Err(DecodeError::Invalid(
        "AAC PS Huffman codeword not in codebook".into(),
    ))
}

/// Read one parameter set (IID or ICC) for `num_env`
/// envelopes: a delta-direction flag per envelope, then
/// Huffman deltas accumulated in frequency (from zero)
/// or in time (from the previous envelope, `prev` for
/// envelope 0). `valid` names the index range check.
#[allow(clippy::too_many_arguments)]
fn read_iidicc(
    bits: &mut Bits,
    df_book: &HuffBook,
    dt_book: &HuffBook,
    num_env: usize,
    count: usize,
    prev: &[i8],
    name: &str,
    valid: impl Fn(i16) -> bool,
) -> DecodeResult<Vec<Vec<i8>>> {
    let mut envelopes: Vec<Vec<i8>> = Vec::with_capacity(num_env);
    for env in 0..num_env {
        let dt = bits.flag()?;
        let book = if dt { dt_book } else { df_book };
        let mut values = Vec::with_capacity(count);
        let mut value: i16 = 0;
        for band in 0..count {
            let delta = huff_dec(bits, book)?;
            value = if dt {
                let reference = if env > 0 {
                    envelopes[env - 1][band] as i16
                } else {
                    prev.get(band).copied().unwrap_or(0) as i16
                };
                reference + delta
            } else {
                value + delta
            };
            if !valid(value) {
                return Err(DecodeError::Invalid(format!(
                    "AAC PS {name} index {value} out of range"
                )));
            }
            values.push(value as i8);
        }
        envelopes.push(values);
    }
    Ok(envelopes)
}

/// Read one IPD/OPD parameter set: delta-direction flag
/// per envelope, Huffman deltas accumulated modulo 8 in
/// frequency (from zero) or time (from `prev`).
fn read_ipdopd(
    bits: &mut Bits,
    df_book: &HuffBook,
    dt_book: &HuffBook,
    num_env: usize,
    count: usize,
    prev: &[u8],
) -> DecodeResult<Vec<Vec<u8>>> {
    let mut envelopes: Vec<Vec<u8>> = Vec::with_capacity(num_env);
    for env in 0..num_env {
        let dt = bits.flag()?;
        let book = if dt { dt_book } else { df_book };
        let mut values = Vec::with_capacity(count);
        let mut value: i16 = 0;
        for band in 0..count {
            let delta = huff_dec(bits, book)?;
            value = if dt {
                let reference = if env > 0 {
                    envelopes[env - 1][band] as i16
                } else {
                    prev.get(band).copied().unwrap_or(0) as i16
                };
                reference + delta
            } else {
                value + delta
            };
            values.push((value & 7) as u8);
            value &= 7;
        }
        envelopes.push(values);
    }
    Ok(envelopes)
}

/// Resize a previous-frame parameter vector to `count`
/// (zero-padding / truncating) for the effective-
/// envelope fix-up after a mode change.
fn resized<T: Copy + Default>(prev: &[T], count: usize) -> Vec<T> {
    (0..count)
        .map(|i| prev.get(i).copied().unwrap_or_default())
        .collect()
}

/// Parse one `ps_data` element located at `start_bit`
/// within `data`, spanning at most `bit_len` bits (the
/// SBR extension container may hold padding or further
/// elements after it; [`PsDecoded::bits_consumed`] says
/// where this element ended). `prev` carries the header
/// in force and time-delta references from the previous
/// frame.
pub fn parse_ps_data(
    data: &[u8],
    start_bit: usize,
    bit_len: usize,
    prev: Option<&PsPrevState>,
) -> DecodeResult<PsDecoded> {
    let end_bit = start_bit
        .checked_add(bit_len)
        .filter(|end| data.len().checked_mul(8).is_some_and(|bits| *end <= bits))
        .ok_or_else(|| DecodeError::Invalid("AAC PS data out of bounds".into()))?;
    let mut bits = Bits {
        data,
        pos: start_bit,
        end: end_bit,
    };
    let header_present = bits.flag()?;
    let header = if header_present {
        let enable_iid = bits.flag()?;
        let iid_mode = if enable_iid {
            let mode = bits.get(3)? as u8;
            if mode > 5 {
                return Err(DecodeError::Invalid(format!(
                    "AAC PS iid_mode {mode} is reserved"
                )));
            }
            Some(mode)
        } else {
            None
        };
        let enable_icc = bits.flag()?;
        let icc_mode = if enable_icc {
            let mode = bits.get(3)? as u8;
            if mode > 5 {
                return Err(DecodeError::Invalid(format!(
                    "AAC PS icc_mode {mode} is reserved"
                )));
            }
            Some(mode)
        } else {
            None
        };
        let enable_ext = bits.flag()?;
        PsHeader {
            enable_iid,
            iid_mode,
            enable_icc,
            icc_mode,
            enable_ext,
        }
    } else {
        prev.map(|p| p.header).ok_or_else(|| {
            DecodeError::Invalid("AAC PS data without header or previous PS header".into())
        })?
    };
    let frame_class = bits.get(1)? as u8;
    let num_env = NUM_ENV[frame_class as usize][bits.get(2)? as usize];
    let mut borders: Vec<i16> = vec![-1];
    if frame_class == 1 {
        for _ in 0..num_env {
            let border = bits.get(5)? as i16;
            if border < *borders.last().unwrap() {
                return Err(DecodeError::Invalid(
                    "AAC PS envelope border_position not monotone".into(),
                ));
            }
            borders.push(border);
        }
    } else {
        for env in 1..=num_env {
            // Fixed borders: env * 32 / num_env - 1
            // (num_env is 1, 2 or 4 here).
            borders.push((env * 32 / num_env) as i16 - 1);
        }
    }

    let prev_iid: &[i8] = prev.map_or(&[], |p| &p.iid);
    let prev_icc: &[i8] = prev.map_or(&[], |p| &p.icc);
    let prev_ipd: &[u8] = prev.map_or(&[], |p| &p.ipd);
    let prev_opd: &[u8] = prev.map_or(&[], |p| &p.opd);

    let nr_iid = header.nr_iid_par();
    let mut iid = if header.enable_iid {
        let (df, dt) = if header.iid_fine() {
            (&IID_DF_FINE, &IID_DT_FINE)
        } else {
            (&IID_DF_COARSE, &IID_DT_COARSE)
        };
        let limit: i16 = if header.iid_fine() { 15 } else { 7 };
        read_iidicc(&mut bits, df, dt, num_env, nr_iid, prev_iid, "IID", |v| {
            v.abs() <= limit
        })?
    } else {
        vec![vec![0i8; nr_iid]; num_env]
    };
    let nr_icc = header.nr_icc_par();
    let mut icc = if header.enable_icc {
        read_iidicc(
            &mut bits,
            &ICC_DF,
            &ICC_DT,
            num_env,
            nr_icc,
            prev_icc,
            "ICC",
            |v| (0..=7).contains(&v),
        )?
    } else {
        vec![vec![0i8; nr_icc]; num_env]
    };

    let nr_ipdopd = header.nr_ipdopd_par();
    let mut enable_ipdopd = false;
    let mut ipd: Vec<Vec<u8>> = vec![vec![0u8; nr_ipdopd]; num_env];
    let mut opd: Vec<Vec<u8>> = vec![vec![0u8; nr_ipdopd]; num_env];
    let mut extension_ids = Vec::new();
    if header.enable_ext {
        let mut count = bits.get(4)? as usize;
        if count == 15 {
            count += bits.get(8)? as usize;
        }
        let ext_bits = count * 8;
        if bits.end - bits.pos < ext_bits {
            return Err(DecodeError::Invalid(
                "AAC PS extension area truncated".into(),
            ));
        }
        let ext_end = bits.pos + ext_bits;
        // Extension elements must fit inside the declared
        // extension area; never read into following data.
        let saved_end = bits.end;
        bits.end = ext_end;
        while ext_end - bits.pos > 7 {
            let id = bits.get(2)? as u8;
            extension_ids.push(id);
            if id == PS_EXTENSION_IPDOPD {
                enable_ipdopd = bits.flag()?;
                if enable_ipdopd {
                    // Per envelope: IPD set, then OPD set.
                    let mut ipd_envs: Vec<Vec<u8>> = Vec::with_capacity(num_env);
                    let mut opd_envs: Vec<Vec<u8>> = Vec::with_capacity(num_env);
                    for env in 0..num_env {
                        let ipd_prev: &[u8] = if env == 0 { prev_ipd } else { &[] };
                        let one = read_ipdopd(
                            &mut bits,
                            &IPD_DF,
                            &IPD_DT,
                            1,
                            nr_ipdopd,
                            // Time-delta within the element
                            // references the previous
                            // envelope, handled by seeding
                            // with it here.
                            if env == 0 {
                                ipd_prev
                            } else {
                                &ipd_envs[env - 1]
                            },
                        )?;
                        ipd_envs.push(one.into_iter().next().unwrap());
                        let one = read_ipdopd(
                            &mut bits,
                            &OPD_DF,
                            &OPD_DT,
                            1,
                            nr_ipdopd,
                            if env == 0 {
                                prev_opd
                            } else {
                                &opd_envs[env - 1]
                            },
                        )?;
                        opd_envs.push(one.into_iter().next().unwrap());
                    }
                    ipd = ipd_envs;
                    opd = opd_envs;
                }
                bits.get(1)?; // reserved_ps
            } else {
                // No length field: the rest of the
                // extension area belongs to this element.
                break;
            }
        }
        bits.end = saved_end;
        bits.pos = ext_end;
    }

    // Effective-envelope fix-up: cover through slot 31.
    if *borders.last().unwrap() < 31 {
        let last_iid = iid
            .last()
            .cloned()
            .unwrap_or_else(|| resized(prev_iid, nr_iid));
        let last_icc = icc
            .last()
            .cloned()
            .unwrap_or_else(|| resized(prev_icc, nr_icc));
        let last_ipd = ipd
            .last()
            .cloned()
            .unwrap_or_else(|| resized(prev_ipd, nr_ipdopd));
        let last_opd = opd
            .last()
            .cloned()
            .unwrap_or_else(|| resized(prev_opd, nr_ipdopd));
        // A zero-envelope frame with a tool disabled
        // still decodes that tool as zeros, not as the
        // previous frame's values.
        iid.push(if header.enable_iid {
            last_iid
        } else {
            vec![0; nr_iid]
        });
        icc.push(if header.enable_icc {
            last_icc
        } else {
            vec![0; nr_icc]
        });
        ipd.push(if enable_ipdopd {
            last_ipd
        } else {
            vec![0; nr_ipdopd]
        });
        opd.push(if enable_ipdopd {
            last_opd
        } else {
            vec![0; nr_ipdopd]
        });
        borders.push(31);
    }

    Ok(PsDecoded {
        header,
        header_present,
        frame_class,
        num_env,
        borders,
        iid,
        icc,
        enable_ipdopd,
        ipd,
        opd,
        extension_ids,
        bits_consumed: bits.pos - start_bit,
    })
}

// ------------------------------------------------------------------
// Hybrid filterbank + allpass decorrelator DSP stages.
//
// Parametric Stereo (HE-AAC v2) DSP stages: the hybrid
// filterbank that refines the lowest SBR QMF band, and
// the allpass decorrelator that synthesizes the
// diffuse component.
//
// Honest scope: PS parameter parsing and stereo mixing
// live above ([`parse_ps_data`] / [`PsSynthesizer`]);
// these stages are the hybrid/allpass DSP building
// blocks. Fixtures are synthetic; no HE-AAC v2 encoder
// stream has been decoded through these stages.
//
// Hybrid filterbank: PS works on 71 hybrid bands — the
// 64-band SBR QMF output with the lowest QMF band split
// into 8 sub-subbands, because one QMF band is far too
// wide at low frequencies for IID/ICC resolution. This
// implementation performs that split as a unitary DFT
// across an 8-slot block of the split band (bin `k` is
// centred `k/8` of a QMF-band width above the band's
// lower edge, wrapping negative offsets into the upper
// bins as usual for a DFT). That is exactly invertible
// ([`PsHybridSynthesis`] reconstructs the QMF slots
// bit-for-bit up to float rounding, one block of delay)
// and energy-preserving, but it is *not* the normative
// 13-tap hybrid prototype filterbank of ISO/IEC
// 14496-3 §8.6: frequency selectivity and transient
// behaviour differ, and the block form adds up to 7
// slots of latency the normative form does not. The
// split geometry (which bands, into how many) is
// configurable so other PS-like layouts can be tested;
// the default is the PS 64 -> 71 geometry.

use crate::aac_sbr::SbrQmfSample;

/// QMF bands in one SBR/PS slot.
pub const PS_QMF_BANDS: usize = 64;
/// Hybrid bands in the default PS geometry (64 QMF with
/// band 0 split into 8).
pub const PS_HYBRID_BANDS: usize = 71;
/// Slots per hybrid block (the split factor of the
/// default geometry; other geometries use the largest
/// split factor as the block length).
pub const PS_HYBRID_BLOCK_SLOTS: usize = 8;

/// One hybrid band's samples for one block. Unsplit QMF
/// bands carry one sample per slot; a band split into
/// `f` sub-subbands carries `block_slots / f` samples
/// (one per sub-block DFT).
#[derive(Clone, Debug, PartialEq)]
pub struct PsHybridBand {
    /// Source QMF band (0..64).
    pub qmf_band: usize,
    /// Sub-subband index within the source band
    /// (0 for unsplit bands).
    pub sub_index: usize,
    pub samples: Vec<SbrQmfSample>,
}

/// One block of hybrid-band samples, in hybrid-band
/// order: split sub-subbands occupy the position of
/// their source QMF band.
#[derive(Clone, Debug, PartialEq)]
pub struct PsHybridFrame {
    pub bands: Vec<PsHybridBand>,
    /// QMF slots this frame represents.
    pub block_slots: usize,
}

impl PsHybridFrame {
    pub fn band_count(&self) -> usize {
        self.bands.len()
    }
    /// Total energy over all hybrid samples. With the
    /// unitary DFT split this equals the energy of the
    /// QMF slots the frame was analysed from (Parseval),
    /// up to float rounding.
    pub fn energy(&self) -> f64 {
        self.bands
            .iter()
            .flat_map(|b| b.samples.iter())
            .map(|s| f64::from(s.energy()))
            .sum()
    }
}

/// Split geometry: `(qmf_band, factor)` pairs. Factors
/// must be powers of two dividing the block length
/// (the largest factor), bands must be distinct and
/// in range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PsHybridGeometry {
    splits: Vec<(usize, usize)>,
    block_slots: usize,
    band_count: usize,
}

impl Default for PsHybridGeometry {
    fn default() -> Self {
        Self::ps_default()
    }
}

impl PsHybridGeometry {
    /// The PS geometry: QMF band 0 split into 8,
    /// 64 -> 71 hybrid bands, 8-slot blocks.
    pub fn ps_default() -> Self {
        Self {
            splits: vec![(0, 8)],
            block_slots: PS_HYBRID_BLOCK_SLOTS,
            band_count: PS_HYBRID_BANDS,
        }
    }

    pub fn new(splits: &[(usize, usize)]) -> DecodeResult<Self> {
        let mut seen = [false; PS_QMF_BANDS];
        let mut block_slots = 1usize;
        let mut band_count = PS_QMF_BANDS;
        for &(band, factor) in splits {
            if band >= PS_QMF_BANDS {
                return Err(DecodeError::Invalid(format!(
                    "PS hybrid split band {band} outside 0..{PS_QMF_BANDS}"
                )));
            }
            if seen[band] {
                return Err(DecodeError::Invalid(format!(
                    "PS hybrid split band {band} given twice"
                )));
            }
            seen[band] = true;
            if factor < 2 || !factor.is_power_of_two() || factor > 64 {
                return Err(DecodeError::Invalid(format!(
                    "PS hybrid split factor {factor} for band {band} \
                     is not a power of two in 2..=64"
                )));
            }
            block_slots = block_slots.max(factor);
            band_count += factor - 1;
        }
        Ok(Self {
            splits: splits.to_vec(),
            block_slots,
            band_count,
        })
    }

    pub fn block_slots(&self) -> usize {
        self.block_slots
    }
    pub fn band_count(&self) -> usize {
        self.band_count
    }
    pub fn split_factor(&self, qmf_band: usize) -> usize {
        self.splits
            .iter()
            .find(|(b, _)| *b == qmf_band)
            .map(|(_, f)| *f)
            .unwrap_or(1)
    }
}

fn dft(input: &[SbrQmfSample], inverse: bool) -> Vec<SbrQmfSample> {
    let n = input.len();
    let scale = 1.0 / (n as f64).sqrt();
    let sign = if inverse { 1.0 } else { -1.0 };
    (0..n)
        .map(|k| {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (t, x) in input.iter().enumerate() {
                let phase = sign * 2.0 * std::f64::consts::PI * (k * t) as f64 / n as f64;
                let (c, s) = (phase.cos(), phase.sin());
                re += f64::from(x.re) * c - f64::from(x.im) * s;
                im += f64::from(x.re) * s + f64::from(x.im) * c;
            }
            SbrQmfSample {
                re: (re * scale) as f32,
                im: (im * scale) as f32,
            }
        })
        .collect()
}

/// Hybrid analysis: QMF slots in, hybrid frames out
/// (one frame per `block_slots` slots; partial blocks
/// are buffered, so the first frame appears after
/// `block_slots` slots).
#[derive(Clone, Debug)]
pub struct PsHybridAnalysis {
    geometry: PsHybridGeometry,
    pending: Vec<[SbrQmfSample; PS_QMF_BANDS]>,
}

impl Default for PsHybridAnalysis {
    fn default() -> Self {
        Self::new(PsHybridGeometry::ps_default())
    }
}

impl PsHybridAnalysis {
    pub fn new(geometry: PsHybridGeometry) -> Self {
        Self {
            geometry,
            pending: Vec::new(),
        }
    }
    pub fn geometry(&self) -> &PsHybridGeometry {
        &self.geometry
    }
    pub fn reset(&mut self) {
        self.pending.clear();
    }
    /// Slots buffered toward the next frame.
    pub fn pending_slots(&self) -> usize {
        self.pending.len()
    }

    pub fn process_slot(&mut self, slot: &[SbrQmfSample; PS_QMF_BANDS]) -> Option<PsHybridFrame> {
        self.pending.push(*slot);
        if self.pending.len() < self.geometry.block_slots {
            return None;
        }
        let block: Vec<[SbrQmfSample; PS_QMF_BANDS]> = std::mem::take(&mut self.pending);
        Some(self.analyse_block(&block))
    }

    fn analyse_block(&self, block: &[[SbrQmfSample; PS_QMF_BANDS]]) -> PsHybridFrame {
        let mut bands = Vec::with_capacity(self.geometry.band_count);
        for qmf_band in 0..PS_QMF_BANDS {
            let factor = self.geometry.split_factor(qmf_band);
            if factor == 1 {
                bands.push(PsHybridBand {
                    qmf_band,
                    sub_index: 0,
                    samples: block.iter().map(|slot| slot[qmf_band]).collect(),
                });
            } else {
                // Sub-block DFTs across time: each group
                // of `factor` consecutive slots yields one
                // sample per sub-subband.
                let mut subs: Vec<Vec<SbrQmfSample>> = vec![Vec::new(); factor];
                for chunk in block.chunks_exact(factor) {
                    let input: Vec<SbrQmfSample> =
                        chunk.iter().map(|slot| slot[qmf_band]).collect();
                    for (k, sample) in dft(&input, false).into_iter().enumerate() {
                        subs[k].push(sample);
                    }
                }
                for (sub_index, samples) in subs.into_iter().enumerate() {
                    bands.push(PsHybridBand {
                        qmf_band,
                        sub_index,
                        samples,
                    });
                }
            }
        }
        PsHybridFrame {
            bands,
            block_slots: block.len(),
        }
    }
}

/// Hybrid synthesis: hybrid frames back to QMF slots.
/// Exact inverse of [`PsHybridAnalysis`] for the same
/// geometry (up to float rounding).
#[derive(Clone, Debug)]
pub struct PsHybridSynthesis {
    geometry: PsHybridGeometry,
}

impl Default for PsHybridSynthesis {
    fn default() -> Self {
        Self::new(PsHybridGeometry::ps_default())
    }
}

impl PsHybridSynthesis {
    pub fn new(geometry: PsHybridGeometry) -> Self {
        Self { geometry }
    }
    pub fn geometry(&self) -> &PsHybridGeometry {
        &self.geometry
    }

    pub fn process_frame(
        &self,
        frame: &PsHybridFrame,
    ) -> DecodeResult<Vec<[SbrQmfSample; PS_QMF_BANDS]>> {
        if frame.block_slots != self.geometry.block_slots
            || frame.bands.len() != self.geometry.band_count
        {
            return Err(DecodeError::Invalid(format!(
                "PS hybrid frame has {} bands / {} slots, geometry \
                 expects {} bands / {} slots",
                frame.bands.len(),
                frame.block_slots,
                self.geometry.band_count,
                self.geometry.block_slots
            )));
        }
        let mut slots = vec![[SbrQmfSample::default(); PS_QMF_BANDS]; frame.block_slots];
        let mut index = 0usize;
        for qmf_band in 0..PS_QMF_BANDS {
            let factor = self.geometry.split_factor(qmf_band);
            if factor == 1 {
                let band = &frame.bands[index];
                index += 1;
                if band.qmf_band != qmf_band || band.samples.len() != frame.block_slots {
                    return Err(DecodeError::Invalid(format!(
                        "PS hybrid band for QMF {qmf_band} is malformed"
                    )));
                }
                for (slot, sample) in slots.iter_mut().zip(&band.samples) {
                    slot[qmf_band] = *sample;
                }
            } else {
                let subs = &frame.bands[index..index + factor];
                index += factor;
                let per_sub = frame.block_slots / factor;
                for (k, band) in subs.iter().enumerate() {
                    if band.qmf_band != qmf_band
                        || band.sub_index != k
                        || band.samples.len() != per_sub
                    {
                        return Err(DecodeError::Invalid(format!(
                            "PS hybrid sub-band {k} of QMF {qmf_band} \
                             is malformed"
                        )));
                    }
                }
                for chunk in 0..per_sub {
                    let bins: Vec<SbrQmfSample> = subs.iter().map(|b| b.samples[chunk]).collect();
                    for (t, sample) in dft(&bins, true).into_iter().enumerate() {
                        slots[chunk * factor + t][qmf_band] = sample;
                    }
                }
            }
        }
        Ok(slots)
    }
}

/// One first-order allpass section with an integer slot
/// delay: `H(z) = (z^-d - a) / (1 - a z^-d)`, magnitude
/// 1 at every frequency for real `a` with `|a| < 1`.
#[derive(Clone, Debug)]
struct PsAllpassSection {
    coeff: f32,
    x_hist: Vec<SbrQmfSample>,
    y_hist: Vec<SbrQmfSample>,
    pos: usize,
}

impl PsAllpassSection {
    fn new(coeff: f32, delay: usize) -> Self {
        Self {
            coeff,
            x_hist: vec![SbrQmfSample::default(); delay],
            y_hist: vec![SbrQmfSample::default(); delay],
            pos: 0,
        }
    }
    fn process(&mut self, x: SbrQmfSample) -> SbrQmfSample {
        let x_d = self.x_hist[self.pos];
        let y_d = self.y_hist[self.pos];
        let y = SbrQmfSample {
            re: x_d.re - self.coeff * x.re + self.coeff * y_d.re,
            im: x_d.im - self.coeff * x.im + self.coeff * y_d.im,
        };
        self.x_hist[self.pos] = x;
        self.y_hist[self.pos] = y;
        self.pos = (self.pos + 1) % self.x_hist.len();
        y
    }
    fn reset(&mut self) {
        self.x_hist.fill(SbrQmfSample::default());
        self.y_hist.fill(SbrQmfSample::default());
        self.pos = 0;
    }
}

/// PS allpass decorrelator: one chain of allpass
/// sections per hybrid band, producing the diffuse
/// (decorrelated) component PS mixing blends against
/// the direct signal to synthesize stereo width /
/// coherence (ICC). Lower bands get longer delays
/// (their slots span more time per cycle), higher
/// bands shorter ones.
///
/// Honest scope: coefficients/delays here are a
/// documented synthetic design in the shape of the
/// normative PS decorrelator (ISO/IEC 14496-3 §8.6,
/// three allpass sections per band with band-dependent
/// delays), not the normative table — the exact
/// fractional-delay allpass coefficients of the spec
/// are not reproduced, so decorrelation quality against
/// a reference HE-AAC v2 stream is unproven. What is
/// proven by tests: magnitude/energy preservation
/// (allpass property), low input/output correlation on
/// synthetic noise, and exact silence/reset behaviour.
/// State advances once per sample presented; in a
/// hybrid frame the split sub-subbands therefore
/// advance fewer steps per block than unsplit bands,
/// matching their lower sample rate.
#[derive(Clone, Debug)]
pub struct PsAllpassDecorrelator {
    bands: Vec<Vec<PsAllpassSection>>,
}

/// Default section coefficients (synthetic, see above).
pub const PS_DECORRELATOR_COEFFS: [f32; 3] = [0.72, -0.55, 0.40];

impl PsAllpassDecorrelator {
    /// Decorrelator for `band_count` hybrid bands
    /// (71 for the default PS geometry).
    pub fn new(band_count: usize) -> DecodeResult<Self> {
        Self::with_coeffs(band_count, &PS_DECORRELATOR_COEFFS)
    }

    pub fn with_coeffs(band_count: usize, coeffs: &[f32]) -> DecodeResult<Self> {
        if band_count == 0 || band_count > 256 {
            return Err(DecodeError::Invalid(format!(
                "PS decorrelator band count {band_count} outside 1..=256"
            )));
        }
        if coeffs.is_empty() || coeffs.len() > 8 {
            return Err(DecodeError::Invalid(format!(
                "PS decorrelator needs 1..=8 allpass sections, got {}",
                coeffs.len()
            )));
        }
        for &a in coeffs {
            if !a.is_finite() || a.abs() >= 1.0 {
                return Err(DecodeError::Invalid(format!(
                    "PS decorrelator allpass coefficient {a} is not                      finite with |a| < 1 (unstable)"
                )));
            }
        }
        let bands = (0..band_count)
            .map(|band| {
                let base = Self::base_delay(band);
                coeffs
                    .iter()
                    .enumerate()
                    .map(|(i, &a)| {
                        let delay = match i {
                            0 => base,
                            1 => base / 2 + 1,
                            _ => 3,
                        };
                        PsAllpassSection::new(a, delay)
                    })
                    .collect()
            })
            .collect();
        Ok(Self { bands })
    }

    /// Longest section delay (slots) for a hybrid band:
    /// low bands decorrelate over longer spans.
    pub fn base_delay(band: usize) -> usize {
        match band {
            0..=8 => 14,
            9..=20 => 10,
            21..=40 => 7,
            _ => 4,
        }
    }

    pub fn band_count(&self) -> usize {
        self.bands.len()
    }

    pub fn reset(&mut self) {
        for band in &mut self.bands {
            for section in band {
                section.reset();
            }
        }
    }

    /// Decorrelate one sample of one band.
    pub fn process_band(
        &mut self,
        band: usize,
        sample: SbrQmfSample,
    ) -> DecodeResult<SbrQmfSample> {
        let band_count = self.bands.len();
        let sections = self.bands.get_mut(band).ok_or_else(|| {
            DecodeError::Invalid(format!(
                "PS decorrelator band {band} outside 0..{band_count}"
            ))
        })?;
        let mut out = sample;
        for section in sections {
            out = section.process(out);
        }
        Ok(out)
    }

    /// Decorrelate one sample per band (length must
    /// match the band count exactly).
    pub fn process_slice(&mut self, input: &[SbrQmfSample]) -> DecodeResult<Vec<SbrQmfSample>> {
        if input.len() != self.bands.len() {
            return Err(DecodeError::Invalid(format!(
                "PS decorrelator slice has {} samples for {} bands",
                input.len(),
                self.bands.len()
            )));
        }
        input
            .iter()
            .enumerate()
            .map(|(band, &sample)| self.process_band(band, sample))
            .collect()
    }

    /// Decorrelate a whole hybrid frame, band by band,
    /// preserving its geometry and sample counts.
    pub fn process_frame(&mut self, frame: &PsHybridFrame) -> DecodeResult<PsHybridFrame> {
        if frame.bands.len() != self.bands.len() {
            return Err(DecodeError::Invalid(format!(
                "PS decorrelator frame has {} bands, decorrelator                  has {}",
                frame.bands.len(),
                self.bands.len()
            )));
        }
        let mut bands = Vec::with_capacity(frame.bands.len());
        for (index, band) in frame.bands.iter().enumerate() {
            let mut samples = Vec::with_capacity(band.samples.len());
            for &sample in &band.samples {
                samples.push(self.process_band(index, sample)?);
            }
            bands.push(PsHybridBand {
                qmf_band: band.qmf_band,
                sub_index: band.sub_index,
                samples,
            });
        }
        Ok(PsHybridFrame {
            bands,
            block_slots: frame.block_slots,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Writer {
        bits: Vec<bool>,
    }
    impl Writer {
        fn put(&mut self, value: u32, n: usize) {
            for i in (0..n).rev() {
                self.bits.push(value & (1 << i) != 0);
            }
        }
        fn flag(&mut self, b: bool) {
            self.put(b as u32, 1);
        }
        fn huff(&mut self, book: &HuffBook, delta: i16) {
            let i = (delta + book.lav) as usize;
            self.put(book.codes[i], book.bits[i] as usize);
        }
        fn bytes(&self) -> Vec<u8> {
            let mut out = vec![0u8; self.bits.len().div_ceil(8)];
            for (i, &bit) in self.bits.iter().enumerate() {
                if bit {
                    out[i / 8] |= 1 << (7 - (i % 8));
                }
            }
            out
        }
        /// Header + fixed frame with `num_env_idx` count
        /// index; parameters are written by the caller.
        fn header(&mut self, iid_mode: Option<u8>, icc_mode: Option<u8>, ext: bool) {
            self.flag(true);
            self.flag(iid_mode.is_some());
            if let Some(m) = iid_mode {
                self.put(m as u32, 3);
            }
            self.flag(icc_mode.is_some());
            if let Some(m) = icc_mode {
                self.put(m as u32, 3);
            }
            self.flag(ext);
        }
    }

    #[test]
    fn huffman_books_are_complete_prefix_codes() {
        for book in ALL_BOOKS {
            assert_eq!(book.codes.len(), book.bits.len());
            let kraft: u64 = book.bits.iter().map(|&b| 1u64 << (20 - b)).sum();
            assert_eq!(kraft, 1 << 20, "book lav {}", book.lav);
            for (i, (&code, &len)) in book.codes.iter().zip(book.bits).enumerate() {
                assert!((1..=20).contains(&len));
                assert!(code < (1u32 << len));
                for (j, (&other, &olen)) in book.codes.iter().zip(book.bits).enumerate() {
                    if i != j && olen >= len {
                        assert_ne!(other >> (olen - len), code, "prefix collision");
                    }
                }
            }
            // Every symbol round-trips through huff_dec.
            for i in 0..book.codes.len() {
                let mut w = Writer::default();
                w.put(book.codes[i], book.bits[i] as usize);
                let data = w.bytes();
                let mut bits = Bits {
                    data: &data,
                    pos: 0,
                    end: w.bits.len(),
                };
                assert_eq!(huff_dec(&mut bits, book).unwrap(), i as i16 - book.lav);
                assert_eq!(bits.pos, w.bits.len());
            }
            // Zero delta is the 1-bit codeword in every
            // book (`0` in the coarse IID/ICC books, `1`
            // in the fine IID and IPD/OPD books).
            if book.lav > 0 {
                let zero = book.lav as usize;
                assert_eq!(book.bits[zero], 1);
                assert!(book.codes[zero] <= 1);
            } else {
                assert_eq!(book.bits[0], 1);
                assert_eq!(book.codes[0], 1);
            }
        }
    }

    #[test]
    fn coarse_iid_icc_frequency_and_time_delta() {
        // iid_mode 0 (10 bands, coarse), icc_mode 0
        // (10 bands), fixed 2 envelopes.
        let mut w = Writer::default();
        w.header(Some(0), Some(0), false);
        w.flag(false); // frame_class 0
        w.put(2, 2); // 2 envelopes
                     // IID env 0, frequency delta: 0,1,2,2,1,0,-1,-2,-2,0
        w.flag(false);
        for d in [0, 1, 1, 0, -1, -1, -1, -1, 0, 2] {
            w.huff(&IID_DF_COARSE, d);
        }
        // IID env 1, time delta: +1 on band 0, -1 on last.
        w.flag(true);
        w.huff(&IID_DT_COARSE, 1);
        for _ in 0..8 {
            w.huff(&IID_DT_COARSE, 0);
        }
        w.huff(&IID_DT_COARSE, -1);
        // ICC env 0 frequency: 0,1,2,3,4,5,6,7,7,7
        w.flag(false);
        for d in [0, 1, 1, 1, 1, 1, 1, 1, 0, 0] {
            w.huff(&ICC_DF, d);
        }
        // ICC env 1 time: all -1 except band 0 stays.
        w.flag(true);
        w.huff(&ICC_DT, 0);
        for _ in 0..9 {
            w.huff(&ICC_DT, -1);
        }
        let data = w.bytes();
        let ps = parse_ps_data(&data, 0, w.bits.len(), None).unwrap();
        assert!(ps.header_present);
        assert_eq!(ps.num_env, 2);
        assert_eq!(ps.borders, vec![-1, 15, 31]);
        assert_eq!(ps.iid[0], vec![0, 1, 2, 2, 1, 0, -1, -2, -2, 0]);
        assert_eq!(ps.iid[1], vec![1, 1, 2, 2, 1, 0, -1, -2, -2, -1]);
        assert_eq!(ps.icc[0], vec![0, 1, 2, 3, 4, 5, 6, 7, 7, 7]);
        assert_eq!(ps.icc[1], vec![0, 0, 1, 2, 3, 4, 5, 6, 6, 6]);
        assert!(!ps.enable_ipdopd);
        assert_eq!(ps.bits_consumed, w.bits.len());
    }

    #[test]
    fn fine_iid_34_bands_and_headerless_time_delta() {
        // iid_mode 5 (34 bands, fine), icc_mode 2
        // (34 bands), fixed 1 envelope, frequency delta.
        let mut w = Writer::default();
        w.header(Some(5), Some(2), false);
        w.flag(false);
        w.put(1, 2); // 1 envelope
        w.flag(false);
        w.huff(&IID_DF_FINE, 15);
        for _ in 0..30 {
            w.huff(&IID_DF_FINE, -1);
        }
        for _ in 0..3 {
            w.huff(&IID_DF_FINE, 1);
        }
        w.flag(false);
        for _ in 0..34 {
            w.huff(&ICC_DF, 0);
        }
        let ps = parse_ps_data(&w.bytes(), 0, w.bits.len(), None).unwrap();
        assert_eq!(ps.iid[0].len(), 34);
        assert_eq!(ps.iid[0][0], 15);
        assert_eq!(ps.iid[0][33], -12);
        assert_eq!(ps.iid[0][30], -15);
        assert!(ps.header.iid_fine());

        // Headerless follow-up: time-delta IID against
        // the previous frame, +1 everywhere (clamped by
        // the writer to stay in range: use -1 on the
        // first band which sits at +15).
        let prev = ps.prev_state();
        let mut w = Writer::default();
        w.flag(false); // no header
        w.flag(false); // fixed
        w.put(1, 2);
        w.flag(true); // IID time delta
        w.huff(&IID_DT_FINE, -1);
        for _ in 0..33 {
            w.huff(&IID_DT_FINE, 1);
        }
        w.flag(true); // ICC time delta, zeros
        for _ in 0..34 {
            w.huff(&ICC_DT, 0);
        }
        let ps2 = parse_ps_data(&w.bytes(), 0, w.bits.len(), Some(&prev)).unwrap();
        assert!(!ps2.header_present);
        assert_eq!(ps2.header, ps.header);
        assert_eq!(ps2.iid[0][0], 14);
        assert_eq!(ps2.iid[0][30], -14);
        // Headerless without previous state is an error.
        assert!(parse_ps_data(&w.bytes(), 0, w.bits.len(), None).is_err());
    }

    #[test]
    fn variable_borders_ipdopd_extension_and_fixup() {
        // iid_mode 1 (20 bands), icc disabled, ext on.
        // Variable frame, 2 envelopes ending at slot 20:
        // the effective fix-up appends a third envelope.
        let mut w = Writer::default();
        w.header(Some(1), None, true);
        w.flag(true); // frame_class 1
        w.put(1, 2); // 2 envelopes
        w.put(7, 5); // border 7
        w.put(20, 5); // border 20
        for _ in 0..2 {
            w.flag(false); // IID frequency delta, zeros
            for _ in 0..20 {
                w.huff(&IID_DF_COARSE, 0);
            }
        }
        // Extension area: build it separately to size it.
        let mut ext = Writer::default();
        ext.put(0, 2); // ps_extension_id 0 = IPD/OPD
        ext.flag(true); // enable_ipdopd
        for env in 0..2 {
            // IPD: frequency delta, +1 steps modulo 8.
            ext.flag(false);
            for _ in 0..11 {
                ext.huff(&IPD_DF, 1);
            }
            // OPD: time delta zeros (env 0 vs zero state).
            ext.flag(true);
            for _ in 0..11 {
                ext.huff(&OPD_DT, 0);
            }
            let _ = env;
        }
        ext.flag(false); // reserved_ps
        let ext_bytes = ext.bits.len().div_ceil(8);
        w.put(ext_bytes as u32, 4);
        for &bit in &ext.bits {
            w.flag(bit);
        }
        for _ in 0..(ext_bytes * 8 - ext.bits.len()) {
            w.flag(false);
        }
        let ps = parse_ps_data(&w.bytes(), 0, w.bits.len(), None).unwrap();
        assert_eq!(ps.num_env, 2);
        assert_eq!(ps.borders, vec![-1, 7, 20, 31]);
        assert_eq!(ps.num_effective_env(), 3);
        assert!(ps.enable_ipdopd);
        assert_eq!(ps.extension_ids, vec![0]);
        assert_eq!(ps.ipd[0], vec![1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3]);
        assert_eq!(ps.ipd[2], ps.ipd[1]);
        assert_eq!(ps.opd[0], vec![0; 11]);
        assert_eq!(ps.icc[0], vec![0; 20]);
        assert_eq!(ps.bits_consumed, w.bits.len());
    }

    #[test]
    fn zero_envelope_frame_reuses_previous_parameters() {
        let prev = PsPrevState {
            header: PsHeader {
                enable_iid: true,
                iid_mode: Some(0),
                enable_icc: true,
                icc_mode: Some(0),
                enable_ext: false,
            },
            iid: vec![3; 10],
            icc: vec![2; 10],
            ipd: vec![1; 5],
            opd: vec![4; 5],
        };
        let mut w = Writer::default();
        w.flag(false); // no header
        w.flag(false); // fixed
        w.put(0, 2); // 0 envelopes
        let ps = parse_ps_data(&w.bytes(), 0, w.bits.len(), Some(&prev)).unwrap();
        assert_eq!(ps.num_env, 0);
        assert_eq!(ps.borders, vec![-1, 31]);
        assert_eq!(ps.iid, vec![vec![3; 10]]);
        assert_eq!(ps.icc, vec![vec![2; 10]]);
        assert!(!ps.enable_ipdopd);
    }

    #[test]
    fn malformed_ps_data_errors_by_name() {
        // Reserved iid_mode.
        let mut w = Writer::default();
        w.flag(true);
        w.flag(true);
        w.put(6, 3);
        let err = parse_ps_data(&w.bytes(), 0, w.bits.len(), None).unwrap_err();
        assert!(err.to_string().contains("iid_mode 6"), "{err}");
        // Reserved icc_mode.
        let mut w = Writer::default();
        w.flag(true);
        w.flag(false);
        w.flag(true);
        w.put(7, 3);
        let err = parse_ps_data(&w.bytes(), 0, w.bits.len(), None).unwrap_err();
        assert!(err.to_string().contains("icc_mode 7"), "{err}");
        // Non-monotone variable borders.
        let mut w = Writer::default();
        w.header(Some(0), None, false);
        w.flag(true);
        w.put(1, 2);
        w.put(20, 5);
        w.put(7, 5);
        let err = parse_ps_data(&w.bytes(), 0, w.bits.len(), None).unwrap_err();
        assert!(err.to_string().contains("not monotone"), "{err}");
        // IID index out of coarse range (frequency delta
        // accumulating past +7).
        let mut w = Writer::default();
        w.header(Some(0), None, false);
        w.flag(false);
        w.put(1, 2);
        w.flag(false);
        w.huff(&IID_DF_COARSE, 7);
        w.huff(&IID_DF_COARSE, 1);
        let err = parse_ps_data(&w.bytes(), 0, w.bits.len(), None).unwrap_err();
        assert!(err.to_string().contains("IID index 8"), "{err}");
        // ICC index out of range.
        let mut w = Writer::default();
        w.header(None, Some(0), false);
        w.flag(false);
        w.put(1, 2);
        w.flag(false);
        w.huff(&ICC_DF, 7);
        w.huff(&ICC_DF, 1);
        let err = parse_ps_data(&w.bytes(), 0, w.bits.len(), None).unwrap_err();
        assert!(err.to_string().contains("ICC index 8"), "{err}");
        // Truncation at every prefix of a valid element
        // never panics.
        let mut w = Writer::default();
        w.header(Some(1), Some(1), true);
        w.flag(false);
        w.put(2, 2);
        for _ in 0..2 {
            w.flag(false);
            for _ in 0..20 {
                w.huff(&IID_DF_COARSE, 0);
            }
        }
        for _ in 0..2 {
            w.flag(false);
            for _ in 0..20 {
                w.huff(&ICC_DF, 0);
            }
        }
        w.put(1, 4); // 1 extension byte
        w.put(3, 2); // unknown ps extension id
        w.put(0, 6);
        let data = w.bytes();
        let ps = parse_ps_data(&data, 0, w.bits.len(), None).unwrap();
        assert_eq!(ps.extension_ids, vec![3]);
        assert!(!ps.enable_ipdopd);
        for cut in 0..w.bits.len() {
            let _ = parse_ps_data(&data, 0, cut, None);
        }
        // Out-of-bounds span.
        assert!(parse_ps_data(&data, 0, data.len() * 8 + 1, None).is_err());
        assert!(parse_ps_data(&data, usize::MAX, usize::MAX, None).is_err());
        // IPD/OPD data overrunning the declared PS
        // extension area must not read into following
        // bits: 1 extension byte cannot hold an IPD set.
        let mut w = Writer::default();
        w.header(Some(1), Some(1), true);
        w.flag(false);
        w.put(1, 2);
        for _ in 0..2 {
            w.flag(false);
            for _ in 0..20 {
                w.huff(&IID_DF_COARSE, 0);
            }
        }
        w.put(1, 4); // 1 extension byte
        w.put(0, 2); // IPD/OPD element
        w.flag(true); // enable_ipdopd, then data overruns
        for _ in 0..64 {
            w.flag(false);
        }
        assert!(parse_ps_data(&w.bytes(), 0, w.bits.len(), None).is_err());
    }
}

#[cfg(test)]
mod synth_tests {
    use super::*;
    use crate::aac_sbr::SbrQmfSample;

    fn make_ps(iid: i8, icc: i8, ipd: Option<u8>) -> PsDecoded {
        PsDecoded {
            header: PsHeader {
                enable_iid: true,
                iid_mode: Some(1),
                enable_icc: true,
                icc_mode: Some(1),
                enable_ext: ipd.is_some(),
            },
            header_present: true,
            frame_class: 0,
            num_env: 1,
            borders: vec![-1, 31],
            iid: vec![vec![iid; 20]],
            icc: vec![vec![icc; 20]],
            enable_ipdopd: ipd.is_some(),
            ipd: vec![vec![ipd.unwrap_or(0); 11]],
            opd: vec![vec![0; 11]],
            extension_ids: Vec::new(),
            bits_consumed: 0,
        }
    }

    /// Deterministic noise-like QMF slots.
    fn noise_slots(seed: &mut u32) -> Vec<[SbrQmfSample; 64]> {
        let mut next = || {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((*seed >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0
        };
        (0..32)
            .map(|_| {
                let mut slot = [SbrQmfSample::default(); 64];
                for s in &mut slot {
                    *s = SbrQmfSample {
                        re: next(),
                        im: next(),
                    };
                }
                slot
            })
            .collect()
    }

    fn slot_energy(slots: &[[SbrQmfSample; 64]]) -> f64 {
        slots.iter().flatten().map(|s| s.energy() as f64).sum()
    }

    fn run(ps: &PsDecoded, frames: usize) -> (f64, f64, f64) {
        // Returns (left energy, right energy, normalized
        // L/R slot correlation) over the second half.
        let mut synth = PsSynthesizer::new();
        let mut seed = 0x1234_5678u32;
        let (mut el, mut er, mut cross) = (0.0f64, 0.0f64, 0.0f64);
        for frame in 0..frames {
            let slots = noise_slots(&mut seed);
            let out = synth.process_frame(&slots, ps).unwrap();
            assert_eq!(out.left.len(), 2048);
            assert_eq!(out.right.len(), 2048);
            if frame >= frames / 2 {
                el += slot_energy(&out.left_slots);
                er += slot_energy(&out.right_slots);
                for (l, r) in out.left_slots.iter().zip(&out.right_slots) {
                    for k in 0..64 {
                        cross += (l[k].re * r[k].re + l[k].im * r[k].im) as f64;
                    }
                }
            }
        }
        (el, er, cross / (el * er).sqrt())
    }

    #[test]
    fn iid_energy_ratio_direction_and_magnitude() {
        // IID +3 coarse: ratio c = 2.2387, power ratio
        // c^2 = 5.01. ICC 5 = uncorrelated.
        let (el, er, _) = run(&make_ps(3, 5, None), 40);
        let ratio = el / er;
        assert!((3.5..7.0).contains(&ratio), "L/R power ratio {ratio}");
        // IID -3 inverts it.
        let (el, er, _) = run(&make_ps(-3, 5, None), 40);
        let ratio = el / er;
        assert!((0.14..0.29).contains(&ratio), "L/R power ratio {ratio}");
        // IID 0 balances energy against the mono input.
        let (el, er, _) = run(&make_ps(0, 5, None), 40);
        assert!((el / er - 1.0).abs() < 0.1, "balanced {} vs {}", el, er);
    }

    #[test]
    fn icc_correlation_coherent_uncorrelated_anticorrelated() {
        let (_, _, corr) = run(&make_ps(0, 0, None), 20);
        assert!(corr > 0.999, "ICC 0 correlation {corr}");
        let (_, _, corr) = run(&make_ps(0, 5, None), 60);
        assert!(corr.abs() < 0.15, "ICC 5 correlation {corr}");
        let (_, _, corr) = run(&make_ps(0, 7, None), 20);
        assert!(corr < -0.999, "ICC 7 correlation {corr}");
        // Intermediate ICC 3 (coherence 0.60092).
        let (_, _, corr) = run(&make_ps(0, 3, None), 60);
        assert!((0.45..0.75).contains(&corr), "ICC 3 correlation {corr}");
    }

    #[test]
    fn ipd_phase_direction() {
        // IPD index 2 = pi/2, OPD 0, coherent: L leads
        // R by pi/2, so sum(L * conj(R)) has angle +pi/2.
        let ps = make_ps(0, 0, Some(2));
        let mut synth = PsSynthesizer::new();
        let mut seed = 99u32;
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for _ in 0..10 {
            let slots = noise_slots(&mut seed);
            let out = synth.process_frame(&slots, &ps).unwrap();
            for (l, r) in out.left_slots.iter().zip(&out.right_slots) {
                for k in 0..64 {
                    re += (l[k].re * r[k].re + l[k].im * r[k].im) as f64;
                    im += (l[k].im * r[k].re - l[k].re * r[k].im) as f64;
                }
            }
        }
        let angle = im.atan2(re);
        assert!(
            (angle - std::f64::consts::FRAC_PI_2).abs() < 0.05,
            "IPD angle {angle}"
        );
    }

    #[test]
    fn silence_dual_mono_and_long_run_finite() {
        let silence = vec![[SbrQmfSample::default(); 64]; 32];
        let mut synth = PsSynthesizer::new();
        let out = synth
            .process_frame(&silence, &make_ps(7, 5, Some(3)))
            .unwrap();
        assert!(out.left.iter().all(|s| *s == 0.0));
        assert!(out.right.iter().all(|s| *s == 0.0));
        // Dual mono: identical channels, exact slots.
        let mut seed = 7u32;
        let slots = noise_slots(&mut seed);
        let out = synth.process_dual_mono(&slots).unwrap();
        assert_eq!(out.left_slots, slots);
        assert_eq!(out.right_slots, slots);
        // Long run with extreme parameters stays finite.
        let ps = make_ps(-7, 6, Some(7));
        for _ in 0..200 {
            let slots = noise_slots(&mut seed);
            let out = synth.process_frame(&slots, &ps).unwrap();
            assert!(out.left.iter().chain(&out.right).all(|s| s.is_finite()));
        }
    }

    #[test]
    fn envelope_interpolation_and_shape_errors() {
        // Two envelopes: hard right, then hard left.
        let mut ps = make_ps(0, 0, None);
        ps.num_env = 2;
        ps.borders = vec![-1, 15, 31];
        ps.iid = vec![vec![-7; 20], vec![7; 20]];
        ps.icc = vec![vec![0; 20], vec![0; 20]];
        ps.ipd = vec![vec![0; 11], vec![0; 11]];
        ps.opd = vec![vec![0; 11], vec![0; 11]];
        let mut synth = PsSynthesizer::new();
        let mut seed = 42u32;
        // First frame: interpolation starts at the
        // first envelope's target, then ramps to the
        // second envelope across its slots.
        let slots = noise_slots(&mut seed);
        let out = synth.process_frame(&slots, &ps).unwrap();
        let first_l = slot_energy(&out.left_slots[..16]);
        let first_r = slot_energy(&out.right_slots[..16]);
        let second_l = slot_energy(&out.left_slots[28..]);
        let second_r = slot_energy(&out.right_slots[28..]);
        assert!(first_r > first_l * 4.0, "first env right-dominant");
        assert!(second_l > second_r * 4.0, "second env ends left-dominant");

        // Shape errors are named, not panics.
        let slots = noise_slots(&mut seed);
        assert!(synth.process_frame(&slots[..31], &ps).is_err());
        let mut bad = slots.clone();
        bad[0][0].re = f32::NAN;
        assert!(synth.process_frame(&bad, &ps).is_err());
        let mut bad_ps = make_ps(0, 0, None);
        bad_ps.iid = vec![vec![0; 10]];
        assert!(synth.process_frame(&slots, &bad_ps).is_err());
        // Non-monotone borders would emit != 32 slots.
        let mut bad_ps = make_ps(0, 0, None);
        bad_ps.borders = vec![-1, 31, 0, 31];
        bad_ps.iid = vec![vec![0; 20]; 3];
        bad_ps.icc = vec![vec![0; 20]; 3];
        bad_ps.ipd = vec![vec![0; 11]; 3];
        bad_ps.opd = vec![vec![0; 11]; 3];
        assert!(synth.process_frame(&slots, &bad_ps).is_err());
        // Hand-built reserved modes must not panic.
        let header = PsHeader {
            enable_iid: true,
            iid_mode: Some(7),
            enable_icc: true,
            icc_mode: Some(6),
            enable_ext: false,
        };
        assert_eq!(header.nr_iid_par(), 34);
        assert_eq!(header.nr_icc_par(), 34);
        assert_eq!(header.nr_ipdopd_par(), 17);
        assert!(synth.process_dual_mono(&slots[..1]).is_err());
    }

    #[test]
    fn dequant_tables_are_monotone_and_centred() {
        assert_eq!(ps_iid_ratio(0, false), 1.0);
        assert_eq!(ps_iid_ratio(0, true), 1.0);
        for fine in [false, true] {
            let limit = if fine { 15 } else { 7 };
            for i in -limit..limit {
                assert!(ps_iid_ratio(i, fine) < ps_iid_ratio(i + 1, fine));
                // Reciprocal symmetry.
                let product = ps_iid_ratio(i, fine) * ps_iid_ratio(-i, fine);
                assert!((product - 1.0).abs() < 0.01, "i {i} product {product}");
            }
        }
        assert_eq!(ps_icc_value(0), 1.0);
        assert_eq!(ps_icc_value(5), 0.0);
        assert_eq!(ps_icc_value(7), -1.0);
    }

    fn slot(seed: u32) -> [SbrQmfSample; PS_QMF_BANDS] {
        // Deterministic pseudo-random slot (LCG).
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        let mut out = [SbrQmfSample::default(); PS_QMF_BANDS];
        for sample in &mut out {
            let mut next = || {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((state >> 9) as f32 / (1 << 23) as f32) - 1.0
            };
            *sample = SbrQmfSample {
                re: next(),
                im: next(),
            };
        }
        out
    }

    #[test]
    fn hybrid_default_geometry_is_71_bands_and_round_trips() {
        let geometry = PsHybridGeometry::ps_default();
        assert_eq!(geometry.band_count(), 71);
        assert_eq!(geometry.block_slots(), 8);
        assert_eq!(geometry.split_factor(0), 8);
        assert_eq!(geometry.split_factor(1), 1);

        let mut analysis = PsHybridAnalysis::default();
        let slots: Vec<_> = (0..16).map(slot).collect();
        let mut frames = Vec::new();
        for (i, s) in slots.iter().enumerate() {
            let frame = analysis.process_slot(s);
            if i % 8 == 7 {
                frames.push(frame.expect("frame every 8 slots"));
            } else {
                assert!(frame.is_none(), "slot {i} buffered");
            }
        }
        assert_eq!(frames.len(), 2);
        let frame = &frames[0];
        assert_eq!(frame.band_count(), 71);
        // Split band: 8 sub-subbands, 1 sample each;
        // unsplit bands carry all 8 slots.
        for k in 0..8 {
            assert_eq!(frame.bands[k].qmf_band, 0);
            assert_eq!(frame.bands[k].sub_index, k);
            assert_eq!(frame.bands[k].samples.len(), 1);
        }
        assert_eq!(frame.bands[8].qmf_band, 1);
        assert_eq!(frame.bands[8].samples.len(), 8);
        assert_eq!(frame.bands[70].qmf_band, 63);

        // Parseval: hybrid energy equals QMF energy.
        let qmf_energy: f64 = slots[..8]
            .iter()
            .flat_map(|s| s.iter())
            .map(|s| f64::from(s.energy()))
            .sum();
        assert!(
            (frame.energy() - qmf_energy).abs() < 1e-3 * qmf_energy,
            "hybrid {} vs qmf {qmf_energy}",
            frame.energy()
        );

        // Exact reconstruction.
        let synthesis = PsHybridSynthesis::default();
        for (f, frame) in frames.iter().enumerate() {
            let back = synthesis.process_frame(frame).unwrap();
            assert_eq!(back.len(), 8);
            for t in 0..8 {
                for band in 0..PS_QMF_BANDS {
                    let want = slots[f * 8 + t][band];
                    let got = back[t][band];
                    assert!(
                        (got.re - want.re).abs() < 1e-5 && (got.im - want.im).abs() < 1e-5,
                        "frame {f} slot {t} band {band}: {got:?} vs {want:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn hybrid_split_band_tone_lands_in_expected_subband() {
        // Band 0 rotating by 2*pi*3/8 per slot is DFT bin
        // 3 of the 8-point split: all its energy must land
        // in sub-subband 3, none in the others.
        let mut analysis = PsHybridAnalysis::default();
        let mut frame = None;
        for t in 0..8 {
            let mut s = [SbrQmfSample::default(); PS_QMF_BANDS];
            let phase = 2.0 * std::f64::consts::PI * 3.0 * t as f64 / 8.0;
            s[0] = SbrQmfSample {
                re: phase.cos() as f32,
                im: phase.sin() as f32,
            };
            frame = analysis.process_slot(&s).or(frame);
        }
        let frame = frame.unwrap();
        for k in 0..8 {
            let e = frame.bands[k].samples[0].energy();
            if k == 3 {
                assert!((e - 8.0).abs() < 1e-4, "bin 3 energy {e}");
            } else {
                assert!(e < 1e-10, "bin {k} leaked energy {e}");
            }
        }
        // Silence in, silence out; reset drops a partial
        // block.
        let mut analysis = PsHybridAnalysis::default();
        for _ in 0..7 {
            assert!(analysis
                .process_slot(&[SbrQmfSample::default(); PS_QMF_BANDS])
                .is_none());
        }
        assert_eq!(analysis.pending_slots(), 7);
        analysis.reset();
        assert_eq!(analysis.pending_slots(), 0);
        let mut frame = None;
        for _ in 0..8 {
            frame = analysis
                .process_slot(&[SbrQmfSample::default(); PS_QMF_BANDS])
                .or(frame);
        }
        assert_eq!(frame.unwrap().energy(), 0.0);
    }

    #[test]
    fn hybrid_custom_geometry_and_rejections() {
        // Two split bands: 64 - 2 + 4 + 2 = 68 bands,
        // block = largest factor = 4 slots.
        let geometry = PsHybridGeometry::new(&[(0, 4), (1, 2)]).unwrap();
        assert_eq!(geometry.band_count(), 68);
        assert_eq!(geometry.block_slots(), 4);
        let mut analysis = PsHybridAnalysis::new(geometry.clone());
        let slots: Vec<_> = (0..4).map(|i| slot(100 + i)).collect();
        let mut frame = None;
        for s in &slots {
            frame = analysis.process_slot(s).or(frame);
        }
        let frame = frame.unwrap();
        assert_eq!(frame.bands[0].samples.len(), 1);
        assert_eq!(frame.bands[4].qmf_band, 1);
        assert_eq!(frame.bands[4].samples.len(), 2);
        let back = PsHybridSynthesis::new(geometry)
            .process_frame(&frame)
            .unwrap();
        for t in 0..4 {
            for band in 0..PS_QMF_BANDS {
                assert!((back[t][band].re - slots[t][band].re).abs() < 1e-5);
                assert!((back[t][band].im - slots[t][band].im).abs() < 1e-5);
            }
        }
        // Bad geometries and mismatched frames are named
        // errors, never panics or silent truncation.
        for bad in [
            &[(64, 8)][..],
            &[(0, 8), (0, 4)][..],
            &[(0, 3)][..],
            &[(0, 1)][..],
            &[(0, 128)][..],
        ] {
            assert!(PsHybridGeometry::new(bad).is_err(), "{bad:?}");
        }
        let synthesis = PsHybridSynthesis::default();
        assert!(synthesis.process_frame(&frame).is_err());
        let mut broken = PsHybridFrame {
            bands: vec![
                PsHybridBand {
                    qmf_band: 0,
                    sub_index: 0,
                    samples: vec![SbrQmfSample::default()],
                };
                71
            ],
            block_slots: 8,
        };
        assert!(synthesis.process_frame(&broken).is_err());
        broken.bands.truncate(70);
        assert!(synthesis.process_frame(&broken).is_err());
    }

    #[test]
    fn decorrelator_preserves_magnitude_and_decorrelates_noise() {
        // Rotating phasor (steady tone in one band):
        // allpass magnitude is 1, so after warm-up the
        // output amplitude equals the input amplitude.
        let mut decorr = PsAllpassDecorrelator::new(PS_HYBRID_BANDS).unwrap();
        assert_eq!(decorr.band_count(), 71);
        let mut last_amp = 0.0f32;
        for t in 0..400 {
            let phase = 0.7 * t as f64;
            let x = SbrQmfSample {
                re: (0.8 * phase.cos()) as f32,
                im: (0.8 * phase.sin()) as f32,
            };
            let y = decorr.process_band(30, x).unwrap();
            last_amp = y.energy().sqrt();
        }
        assert!((last_amp - 0.8).abs() < 0.01, "tone amp {last_amp}");

        // Synthetic white noise in a low and a high band:
        // output energy tracks input energy (allpass)
        // while lag-0 correlation collapses.
        for band in [2usize, 60] {
            let mut decorr = PsAllpassDecorrelator::new(PS_HYBRID_BANDS).unwrap();
            // Splitmix64 noise: an LCG's lag autocorrelation
            // would masquerade as decorrelator correlation.
            let mut state = 0x1234_5678_9abc_def0u64 ^ band as u64;
            let mut next = || {
                state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = state;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                z ^= z >> 31;
                ((z >> 40) as f32 / (1 << 23) as f32) - 1.0
            };
            let (mut e_in, mut e_out, mut cross) = (0.0f64, 0.0f64, 0.0f64);
            for t in 0..4000 {
                let x = SbrQmfSample {
                    re: next(),
                    im: next(),
                };
                let y = decorr.process_band(band, x).unwrap();
                if t >= 500 {
                    e_in += f64::from(x.energy());
                    e_out += f64::from(y.energy());
                    cross += f64::from(x.re * y.re + x.im * y.im);
                }
            }
            let ratio = e_out / e_in;
            assert!(
                (0.9..1.1).contains(&ratio),
                "band {band} energy ratio {ratio}"
            );
            let corr = cross / (e_in * e_out).sqrt();
            assert!(corr.abs() < 0.35, "band {band} correlation {corr}");
        }
    }

    #[test]
    fn decorrelator_frame_slice_reset_and_rejections() {
        // Frame path preserves geometry; silence stays
        // silence; reset restores the initial response.
        let mut analysis = PsHybridAnalysis::default();
        let mut frame = None;
        for i in 0..8 {
            frame = analysis.process_slot(&slot(i)).or(frame);
        }
        let frame = frame.unwrap();
        let mut decorr = PsAllpassDecorrelator::new(PS_HYBRID_BANDS).unwrap();
        let out = decorr.process_frame(&frame).unwrap();
        assert_eq!(out.band_count(), 71);
        assert_eq!(out.block_slots, 8);
        for (a, b) in frame.bands.iter().zip(&out.bands) {
            assert_eq!(a.qmf_band, b.qmf_band);
            assert_eq!(a.samples.len(), b.samples.len());
            assert!(b
                .samples
                .iter()
                .all(|s| s.re.is_finite() && s.im.is_finite()));
        }
        let silent = PsHybridFrame {
            bands: frame
                .bands
                .iter()
                .map(|b| PsHybridBand {
                    qmf_band: b.qmf_band,
                    sub_index: b.sub_index,
                    samples: vec![SbrQmfSample::default(); b.samples.len()],
                })
                .collect(),
            block_slots: 8,
        };
        let mut decorr = PsAllpassDecorrelator::new(PS_HYBRID_BANDS).unwrap();
        assert_eq!(decorr.process_frame(&silent).unwrap().energy(), 0.0);

        let impulse = SbrQmfSample { re: 1.0, im: 0.0 };
        let first = decorr.process_band(0, impulse).unwrap();
        decorr.reset();
        assert_eq!(decorr.process_band(0, impulse).unwrap(), first);
        // Immediate response is the product of section
        // feed-forward terms: (-0.72)(0.55)(-0.40).
        assert!((first.re - 0.1584).abs() < 1e-6, "{first:?}");
        assert_eq!(first.im, 0.0);

        // Slice path and named rejections.
        let mut decorr = PsAllpassDecorrelator::new(4).unwrap();
        assert_eq!(
            decorr
                .process_slice(&[SbrQmfSample::default(); 4])
                .unwrap()
                .len(),
            4
        );
        assert!(decorr.process_slice(&[SbrQmfSample::default(); 3]).is_err());
        assert!(decorr.process_band(4, impulse).is_err());
        assert!(PsAllpassDecorrelator::new(0).is_err());
        assert!(PsAllpassDecorrelator::new(257).is_err());
        assert!(PsAllpassDecorrelator::with_coeffs(71, &[]).is_err());
        assert!(PsAllpassDecorrelator::with_coeffs(71, &[1.0]).is_err());
        assert!(PsAllpassDecorrelator::with_coeffs(71, &[f32::NAN]).is_err());
        assert_eq!(PsAllpassDecorrelator::base_delay(0), 14);
        assert_eq!(PsAllpassDecorrelator::base_delay(70), 4);
    }
}
