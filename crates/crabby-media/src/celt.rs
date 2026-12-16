//! Opus CELT range decoder, band energies and bit allocation
//! (RFC 6716 §4.1, §4.3.1–§4.3.3) — milestones 1–3 of the
//! design in `docs/OPUS_CELT_DESIGN.md`.
//!
//! What is real here: the entropy (range) decoder with raw-bit
//! reading from the end of the frame, `tell`/`tell_frac`
//! accounting, Laplace decoding, the CELT frame header
//! (silence / post-filter / transient / intra), coarse + fine
//! band-energy decoding with inter/intra prediction, TF and
//! spread decoding, band boosts, allocation trim, and the
//! implicit bit allocation (static-vector interpolation, band
//! skipping, intensity/dual-stereo signalling, fine-energy vs
//! shape split and fine priorities). Energies are log2-domain
//! values relative to the per-band means ([`BAND_MEANS`]);
//! add the mean for the absolute log2 band energy.
//!
//! PVQ shape decoding, denormalisation and IMDCT synthesis
//! live in [`crate::celt_synth`] (milestone 4), which
//! continues from the range decoder this module returns
//! positioned after fine energy; the final energy
//! refinement ([`finalise_energies`]) is called there once
//! the residual is consumed, because its raw bits are read
//! after the residual's raw bits. Nothing here makes Opus
//! `decodable()`; that stays honestly false until PCM
//! synthesis passes the design doc's SNR gate (it does not
//! yet — see the honesty note in [`crate::celt_synth`]).
//!
//! Honesty note on allocation exactness: the allocation
//! procedure and tables follow RFC 6716 (Table 55 band
//! edges, Table 57 static allocation, Table 58 trim PDF and
//! the §4.3.3 procedure), and per-band caps are derived
//! from the pulse-cache / split-angle cost recursion rather
//! than transcribed from the reference cap table. No
//! reference-trace comparison has proven the allocation
//! bit-exact, and high-rate decode decorrelation (see
//! [`crate::celt_synth`]) means some stage is still inexact;
//! this module must not be described as bit-exact allocation
//! (design milestone 3's go/no-go gate is still open).

use crate::decoder::{DecodeError, DecodeResult};

/// Number of CELT energy bands in the 48 kHz mode.
pub const NB_BANDS: usize = 21;
/// Band edges in MDCT bins at the shortest frame size
/// (RFC 6716 Table 55); band `i` at frame-size shift `LM`
/// covers `(EBANDS[i+1]-EBANDS[i]) << LM` bins per channel.
pub const EBANDS: [usize; NB_BANDS + 1] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 34, 40, 48, 60, 78, 100,
];

/// Bins per channel in `band` at frame-size shift `lm`
/// (0 = 2.5 ms … 3 = 20 ms).
pub fn band_bins(band: usize, lm: usize) -> usize {
    (EBANDS[band + 1] - EBANDS[band]) << lm
}

/// Mean log2 band energies (RFC 6716 Appendix A, quantised
/// in Q4 in the reference; stored here as exact fractions).
/// Decoded energies are relative to these means.
pub const BAND_MEANS: [f32; NB_BANDS] = [
    103.0 / 16.0,
    100.0 / 16.0,
    92.0 / 16.0,
    85.0 / 16.0,
    81.0 / 16.0,
    77.0 / 16.0,
    72.0 / 16.0,
    70.0 / 16.0,
    78.0 / 16.0,
    75.0 / 16.0,
    73.0 / 16.0,
    71.0 / 16.0,
    78.0 / 16.0,
    74.0 / 16.0,
    69.0 / 16.0,
    72.0 / 16.0,
    70.0 / 16.0,
    74.0 / 16.0,
    76.0 / 16.0,
    71.0 / 16.0,
    60.0 / 16.0,
];

/// `log2(band width)` in eighth bits, per band (used by the
/// fine-energy split in allocation).
pub(crate) const LOG_N: [i32; NB_BANDS] = [
    0, 0, 0, 0, 0, 0, 0, 0, 8, 8, 8, 8, 16, 16, 16, 21, 21, 24, 29, 34, 36,
];

/// Static allocation vectors (RFC 6716 Table 57), indexed
/// `[quality][band]`, units of 1/32 bit per MDCT bin.
/// Quality 0 is all-zero (the interpolation floor).
const ALLOC_VECTORS: [[i32; NB_BANDS]; 11] = [
    [0; NB_BANDS],
    [
        90, 80, 75, 69, 63, 56, 49, 40, 34, 29, 20, 18, 10, 0, 0, 0, 0, 0, 0, 0, 0,
    ],
    [
        110, 100, 90, 84, 78, 71, 65, 58, 51, 45, 39, 32, 26, 20, 12, 0, 0, 0, 0, 0, 0,
    ],
    [
        118, 110, 103, 93, 86, 80, 75, 70, 65, 59, 53, 47, 40, 31, 23, 15, 4, 0, 0, 0, 0,
    ],
    [
        126, 119, 112, 104, 95, 89, 83, 78, 72, 66, 60, 54, 47, 39, 32, 25, 17, 12, 1, 0, 0,
    ],
    [
        134, 127, 120, 114, 103, 97, 91, 85, 78, 72, 66, 60, 54, 47, 41, 35, 29, 23, 16, 10, 1,
    ],
    [
        144, 137, 130, 124, 113, 107, 101, 95, 88, 82, 76, 70, 64, 57, 51, 45, 39, 33, 26, 15, 1,
    ],
    [
        152, 145, 138, 132, 123, 117, 111, 105, 98, 92, 86, 80, 74, 67, 61, 55, 49, 43, 36, 20, 1,
    ],
    [
        162, 155, 148, 142, 133, 127, 121, 115, 108, 102, 96, 90, 84, 77, 71, 65, 59, 53, 46, 30, 1,
    ],
    [
        172, 165, 158, 152, 143, 137, 131, 125, 118, 112, 106, 100, 94, 87, 81, 75, 69, 63, 56, 45,
        20,
    ],
    [
        200, 200, 200, 200, 200, 200, 200, 200, 198, 193, 188, 183, 178, 173, 168, 163, 158, 153,
        148, 129, 104,
    ],
];

/// Coarse-energy Laplace model parameters (RFC 6716
/// Appendix A): `[LM][intra][2*band] = P(0) in Q8`,
/// `[LM][intra][2*band+1] = decay in Q8`.
const E_PROB_MODEL: [[[u8; 42]; 2]; 4] = [
    [
        // 120-sample frames, inter then intra.
        [
            72, 127, 65, 129, 66, 128, 65, 128, 64, 128, 62, 128, 64, 128, 64, 128, 92, 78, 92, 79,
            92, 78, 90, 79, 116, 41, 115, 40, 114, 40, 132, 26, 132, 26, 145, 17, 161, 12, 176, 10,
            177, 11,
        ],
        [
            24, 179, 48, 138, 54, 135, 54, 132, 53, 134, 56, 133, 55, 132, 55, 132, 61, 114, 70,
            96, 74, 88, 75, 88, 87, 74, 89, 66, 91, 67, 100, 59, 108, 50, 120, 40, 122, 37, 97, 43,
            78, 50,
        ],
    ],
    [
        // 240-sample frames.
        [
            83, 78, 84, 81, 88, 75, 86, 74, 87, 71, 90, 73, 93, 74, 93, 74, 109, 40, 114, 36, 117,
            34, 117, 34, 143, 17, 145, 18, 146, 19, 162, 12, 165, 10, 178, 7, 189, 6, 190, 8, 177,
            9,
        ],
        [
            23, 178, 54, 115, 63, 102, 66, 98, 69, 99, 74, 89, 71, 91, 73, 91, 78, 89, 86, 80, 92,
            66, 93, 64, 102, 59, 103, 60, 104, 60, 117, 52, 123, 44, 138, 35, 133, 31, 97, 38, 77,
            45,
        ],
    ],
    [
        // 480-sample frames.
        [
            61, 90, 93, 60, 105, 42, 107, 41, 110, 45, 116, 38, 113, 38, 112, 38, 124, 26, 132, 27,
            136, 19, 140, 20, 155, 14, 159, 16, 158, 18, 170, 13, 177, 10, 187, 8, 192, 6, 175, 9,
            159, 10,
        ],
        [
            21, 178, 59, 110, 71, 86, 75, 85, 84, 83, 91, 66, 88, 73, 87, 72, 92, 75, 98, 72, 105,
            58, 107, 54, 115, 52, 114, 55, 112, 56, 129, 51, 132, 40, 150, 33, 140, 29, 98, 35, 77,
            42,
        ],
    ],
    [
        // 960-sample frames.
        [
            42, 121, 96, 66, 108, 43, 111, 40, 117, 44, 123, 32, 120, 36, 119, 33, 127, 33, 134,
            34, 139, 21, 147, 23, 152, 20, 158, 25, 154, 26, 166, 21, 173, 16, 184, 13, 184, 10,
            150, 13, 139, 15,
        ],
        [
            22, 178, 63, 114, 74, 82, 84, 83, 92, 82, 103, 62, 96, 72, 96, 67, 101, 73, 107, 72,
            113, 55, 118, 52, 125, 52, 118, 52, 117, 55, 135, 49, 137, 39, 157, 32, 145, 29, 97,
            33, 77, 40,
        ],
    ],
];

/// Inter-frame energy prediction coefficients by LM, and the
/// frequency-domain (beta) coefficients; intra uses
/// `coef = 0`, `beta = BETA_INTRA`. Exact Q15 fractions from
/// RFC 6716 Appendix A.
const PRED_COEF: [f32; 4] = [
    29440.0 / 32768.0,
    26112.0 / 32768.0,
    21248.0 / 32768.0,
    16384.0 / 32768.0,
];
const BETA_COEF: [f32; 4] = [
    30147.0 / 32768.0,
    22282.0 / 32768.0,
    12124.0 / 32768.0,
    6554.0 / 32768.0,
];
const BETA_INTRA: f32 = 4915.0 / 32768.0;

/// Inverse CDFs (total = 2^ftb; entry k is the frequency
/// above symbol k). Trim PDF is RFC 6716 Table 58
/// ({2,2,5,10,22,46,22,10,5,2,2}/128); spread is
/// {7,2,21,2}/32; tapset is {2,1,1}/4.
const TRIM_ICDF: [u8; 11] = [126, 124, 119, 109, 87, 41, 19, 9, 4, 2, 0];
const SPREAD_ICDF: [u8; 4] = [25, 23, 2, 0];
const TAPSET_ICDF: [u8; 3] = [2, 1, 0];
const SMALL_ENERGY_ICDF: [u8; 3] = [2, 1, 0];

/// Conservative `log2(n+1)` in eighth bits for n = 0..=23,
/// used to reserve bits for the intensity-stereo parameter.
const LOG2_FRAC_TABLE: [i32; 24] = [
    0, 8, 13, 16, 19, 21, 23, 24, 26, 27, 28, 29, 30, 31, 32, 32, 33, 34, 34, 35, 36, 36, 37, 37,
];

const MAX_FINE_BITS: i32 = 8;
const FINE_OFFSET: i32 = 21;
const ALLOC_STEPS: u32 = 6;

fn ilog(x: u32) -> i32 {
    // floor(log2(x)) + 1 for x > 0, else 0 (EC_ILOG).
    32 - x.leading_zeros() as i32
}

/// The Opus range decoder (RFC 6716 §4.1) over one frame.
///
/// Range-coded symbols are read forward from the first byte;
/// raw bits ([`RangeDecoder::bits`]) are read backward from
/// the last byte, least-significant bit first. Reads past
/// either end return zero bytes, exactly as the reference
/// does, so corrupt/truncated frames decode to *something*
/// bounded instead of panicking; callers gate symbol reads
/// on [`RangeDecoder::tell`] against the frame budget the
/// same way the reference does.
pub struct RangeDecoder<'a> {
    buf: &'a [u8],
    /// Next forward byte to consume during renormalisation.
    offs: usize,
    /// Low bit of the last forward byte consumed; it becomes
    /// the high bit of the next renormalisation symbol.
    rem: u32,
    /// `rng`: size of the current range.
    rng: u32,
    /// `val`: high end of the current range minus the coded
    /// value, minus one.
    val: u32,
    /// Raw-bit reader state, from the end of the frame.
    end_offs: usize,
    end_window: u32,
    nend_bits: u32,
    /// Total bits consumed, in the reference's accounting
    /// (see `tell`).
    nbits_total: i32,
}

impl<'a> RangeDecoder<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        let first = buf.first().copied().unwrap_or(0) as u32;
        let mut dec = RangeDecoder {
            buf,
            offs: 1,
            rem: first & 1,
            rng: 128,
            val: 127 - (first >> 1),
            end_offs: 0,
            end_window: 0,
            nend_bits: 0,
            nbits_total: 9,
        };
        dec.normalize();
        dec
    }

    /// Frame length in bytes (the reference's `storage`).
    pub fn storage(&self) -> usize {
        self.buf.len()
    }

    /// Current `(val, rng)` state. Every conformant decoder
    /// ends a frame in the same state, which is the
    /// bit-exactness check of RFC 6716 §6 once PVQ lands.
    pub fn state(&self) -> (u32, u32) {
        (self.val, self.rng)
    }

    fn normalize(&mut self) {
        // Renormalise until rng > 2^23, shifting in one
        // 8-bit symbol per step: the carried low bit of the
        // previous byte followed by the top 7 bits of the
        // next (RFC 6716 §4.1.2.1).
        while self.rng <= 1 << 23 {
            let next = self.buf.get(self.offs).copied().unwrap_or(0) as u32;
            self.offs += 1;
            let sym = (self.rem << 7) | (next >> 1);
            self.rem = next & 1;
            self.val = (self.val << 8).wrapping_add(255 - sym);
            self.rng <<= 8;
            self.nbits_total += 8;
        }
    }

    /// The frequency the coded value falls on, for a
    /// distribution of total frequency `ft` (ec_decode).
    fn decode(&self, ft: u32) -> u32 {
        let s = (self.rng / ft).max(1);
        let fs = ft.saturating_sub((self.val / s).saturating_add(1).min(ft));
        fs
    }

    /// Narrow the range to interval `[fl, fh)` of `ft` and
    /// renormalise (ec_dec_update).
    fn update(&mut self, fl: u32, fh: u32, ft: u32) {
        let s = self.rng / ft;
        self.val = self.val.wrapping_sub(s.wrapping_mul(ft - fh));
        self.rng = if fl > 0 {
            s.wrapping_mul(fh - fl)
        } else {
            self.rng - s.wrapping_mul(ft - fh)
        };
        self.normalize();
    }

    /// Decode one symbol from an inverse CDF: `icdf[k]` is
    /// the total frequency above symbol `k`, out of
    /// `2^ftb`, and the last entry is 0.
    pub fn icdf(&mut self, icdf: &[u8], ftb: u32) -> usize {
        let total = 1u32 << ftb;
        let fs = self.decode(total);
        let mut k = 0usize;
        while k + 1 < icdf.len() && total - icdf[k] as u32 <= fs {
            k += 1;
        }
        let fl = if k == 0 {
            0
        } else {
            total - icdf[k - 1] as u32
        };
        let fh = total - icdf[k] as u32;
        self.update(fl, fh, total);
        k
    }

    /// Decode a bit that is 1 with probability `1/2^logp`.
    pub fn bit_logp(&mut self, logp: u32) -> bool {
        let r = self.rng >> logp;
        if self.val >= r {
            self.val -= r;
            self.rng -= r;
            self.normalize();
            false
        } else {
            self.rng = r;
            self.normalize();
            true
        }
    }

    /// Decode a uniformly distributed symbol in `0..total`
    /// with the range decoder (total >= 2).
    fn uniform(&mut self, total: u32) -> u32 {
        let fs = self.decode(total);
        self.update(fs, fs + 1, total);
        fs
    }

    /// Decode a uniformly distributed integer in `0..total`
    /// (RFC 6716 §4.1.5): the high bits are range-coded,
    /// the low bits (when total is large) are raw.
    pub fn uint(&mut self, total: u32) -> u32 {
        debug_assert!(total >= 2);
        let ft = total - 1;
        let ftb = ilog(ft) as u32;
        if ftb > 8 {
            let low_bits = ftb - 8;
            let low = self.bits(low_bits);
            let high = self.uniform((ft >> low_bits) + 1);
            (high << low_bits) | low
        } else {
            self.uniform(total)
        }
    }

    /// [`RangeDecoder::uint`] for totals up to 2^32, as
    /// needed for PVQ codebook indices (RFC 6716 §4.3.4.2
    /// caps codebooks at 32 bits, so the total itself may
    /// not fit in a `u32`). Same §4.1.5 procedure: low bits
    /// raw, high bits range-coded.
    pub fn uint_wide(&mut self, total: u64) -> u64 {
        debug_assert!(total >= 2 && total <= 1 << 32);
        let ft = total - 1;
        let ftb = 64 - ft.leading_zeros();
        if ftb > 8 {
            let low_bits = ftb - 8;
            let low = self.bits(low_bits) as u64;
            let high = self.uniform(((ft >> low_bits) + 1) as u32) as u64;
            (high << low_bits) | low
        } else {
            self.uniform(total as u32) as u64
        }
    }

    /// Read `bits` (at most 25) raw bits from the end of
    /// the frame, least-significant bit first (§4.1.4).
    pub fn bits(&mut self, bits: u32) -> u32 {
        debug_assert!(bits <= 25);
        if bits == 0 {
            return 0;
        }
        let mut window = self.end_window;
        let mut avail = self.nend_bits;
        if avail < bits {
            while avail <= 24 {
                let byte = if self.end_offs < self.buf.len() {
                    self.buf[self.buf.len() - 1 - self.end_offs] as u32
                } else {
                    0
                };
                self.end_offs += 1;
                window |= byte << avail;
                avail += 8;
            }
        }
        let ret = window & ((1u32 << bits) - 1);
        self.end_window = window >> bits;
        self.nend_bits = avail - bits;
        self.nbits_total += bits as i32;
        ret
    }

    /// Bits consumed so far, rounded up (ec_tell).
    pub fn tell(&self) -> i32 {
        self.nbits_total - ilog(self.rng)
    }

    /// Bits consumed so far in eighth-bit units
    /// (ec_tell_frac); allocation decisions consume this.
    pub fn tell_frac(&self) -> i32 {
        let nbits = self.nbits_total << 3;
        let mut lg = ilog(self.rng);
        let mut r = self.rng >> (lg - 16);
        for _ in 0..3 {
            r = ((r as u64 * r as u64) >> 15) as u32;
            let bit = (r >> 16) as i32;
            lg = 2 * lg + bit;
            r >>= bit;
        }
        nbits - lg
    }

    /// Decode a Laplace-distributed signed integer
    /// (RFC 6716 §4.3.2.1): `fs0` is the frequency of zero
    /// out of 32768, `decay` the geometric decay in Q15.
    /// Negative values occupy the lower half of each
    /// magnitude interval.
    pub fn laplace(&mut self, fs0: u32, decay: i32) -> i32 {
        let fm = self.decode(32768);
        let mut fl = 0u32;
        let mut fs = fs0;
        let mut val = 0i32;
        if fm >= fs {
            val = 1;
            fl = fs;
            // Frequency of magnitude 1 (per sign), including
            // the guaranteed minimum probability of 1/32768.
            let ft = 32768 - 32 - fs0;
            fs = ((ft as i64 * (16384 - decay) as i64) >> 15) as u32 + 1;
            while fs > 1 && fm >= fl + 2 * fs {
                fs *= 2;
                fl += fs;
                fs = (((fs - 2) as i64 * decay as i64) >> 15) as u32 + 1;
                val += 1;
            }
            if fs <= 1 {
                // Tail: every further magnitude has the
                // minimum probability, per sign.
                let di = (fm - fl) >> 1;
                val += di as i32;
                fl += 2 * di;
                fs = 1;
            }
            if fm < fl + fs {
                val = -val;
            } else {
                fl += fs;
            }
        }
        self.update(fl, (fl + fs).min(32768), 32768);
        val
    }
}

/// CELT frame header fields decoded before the energies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CeltHeader {
    pub silence: bool,
    /// Post-filter parameters when signalled:
    /// (period 15..=1022, gain index 0..=7, tapset 0..=2).
    pub postfilter: Option<(u32, u32, usize)>,
    pub transient: bool,
    pub intra: bool,
}

/// Bit allocation result for one frame. All bit counts are
/// in eighth-bit units unless named otherwise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CeltAllocation {
    /// Shape (PVQ) allocation per band, eighth bits. This
    /// is the input the PVQ stage converts to pulses.
    pub shape_bits: [i32; NB_BANDS],
    /// Fine-energy bits per band per channel.
    pub fine_bits: [i32; NB_BANDS],
    /// Final-refinement priority per band (0 first).
    pub fine_priority: [i32; NB_BANDS],
    /// Band boosts decoded from the stream, eighth bits.
    pub boosts: [i32; NB_BANDS],
    /// Bands `start..coded_bands` received shape bits;
    /// bands at/above it were skipped (fine energy only).
    pub coded_bands: usize,
    /// First band at/above which intensity stereo applies
    /// (== start when unused). Stereo only.
    pub intensity_band: usize,
    pub dual_stereo: bool,
    pub alloc_trim: usize,
    pub spread: usize,
    /// Anti-collapse bit was reserved in the allocation.
    pub anti_collapse_reserved: bool,
    /// Eighth bits left unallocated after the fine/shape
    /// split (usually 0 except at very high rates); these
    /// plus whatever PVQ does not consume fund the final
    /// energy refinement.
    pub remaining_eighth_bits: i32,
}

impl Default for CeltAllocation {
    fn default() -> Self {
        CeltAllocation {
            shape_bits: [0; NB_BANDS],
            fine_bits: [0; NB_BANDS],
            fine_priority: [1; NB_BANDS],
            boosts: [0; NB_BANDS],
            coded_bands: 0,
            intensity_band: 0,
            dual_stereo: false,
            alloc_trim: 5,
            spread: 2,
            anti_collapse_reserved: false,
            remaining_eighth_bits: 0,
        }
    }
}

/// Everything decoded from one CELT frame up to (but not
/// including) the PVQ residual.
#[derive(Clone, Debug)]
pub struct CeltFrameAnalysis {
    pub header: CeltHeader,
    /// Frame-size shift: 0 = 2.5 ms … 3 = 20 ms.
    pub lm: usize,
    pub channels: usize,
    /// Coded band range is `0..end_band` (CELT-only).
    pub end_band: usize,
    /// Coarse+fine log2 band energies relative to
    /// [`BAND_MEANS`], per channel. Bands at/above
    /// `end_band` are set to -14 (the reference's
    /// out-of-band floor, relative units).
    pub energies: [[f32; NB_BANDS]; 2],
    /// TF resolution adjustment per band (-3..=3).
    pub tf_res: [i32; NB_BANDS],
    pub allocation: CeltAllocation,
    /// Range-decoder bit consumption after fine energy.
    pub tell: i32,
    pub tell_frac: i32,
}

impl CeltFrameAnalysis {
    /// Absolute log2 band energy (mean added back).
    pub fn absolute_energy(&self, channel: usize, band: usize) -> f32 {
        self.energies[channel][band] + BAND_MEANS[band]
    }
}

/// Stateful CELT energy predictor. The only cross-frame
/// state the energy/allocation stages need is the previous
/// frame's band energies; synthesis state (overlap,
/// post-filter history) belongs to the later PVQ/IMDCT
/// stage and is not faked here.
#[derive(Clone, Debug)]
pub struct CeltEnergyState {
    old_energies: [[f32; NB_BANDS]; 2],
}

impl Default for CeltEnergyState {
    fn default() -> Self {
        CeltEnergyState {
            old_energies: [[0.0; NB_BANDS]; 2],
        }
    }
}

/// End band for a CELT TOC config (16..=31): NB/WB/SWB/FB
/// code 13/17/19/21 bands. `None` for SILK/Hybrid configs.
pub fn celt_end_band(config: u8) -> Option<usize> {
    match config {
        16..=19 => Some(13),
        20..=23 => Some(17),
        24..=27 => Some(19),
        28..=31 => Some(21),
        _ => None,
    }
}

const TF_SELECT_TABLE: [[[[i32; 2]; 2]; 2]; 4] = [
    // [LM][transient][tf_select][tf_change]
    [[[0, -1], [0, -1]], [[0, -1], [0, -1]]],
    [[[0, -1], [1, 0]], [[1, -1], [1, -1]]],
    [[[0, -2], [2, 0]], [[1, -1], [1, -1]]],
    [[[0, -2], [3, 0]], [[1, -1], [1, -1]]],
];

impl CeltEnergyState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.old_energies = [[0.0; NB_BANDS]; 2];
    }

    /// Decode one CELT-only frame (the frame bytes after the
    /// Opus TOC, as split by [`crate::opus::parse_opus_packet`])
    /// through header, energies, TF/spread, allocation and
    /// fine energy. SILK/Hybrid configs are an honest
    /// `Unsupported`, never silently treated as CELT.
    pub fn decode_frame(
        &mut self,
        frame: &[u8],
        config: u8,
        channels: usize,
    ) -> DecodeResult<CeltFrameAnalysis> {
        Ok(self.decode_frame_continuing(frame, config, channels)?.0)
    }

    /// As [`CeltEnergyState::decode_frame`], but also return
    /// the range decoder positioned exactly after fine
    /// energy, so the PVQ residual stage
    /// ([`crate::celt_synth`]) can continue decoding the
    /// same frame. The caller must call
    /// [`CeltEnergyState::commit_energies`] after the final
    /// energy refinement so the inter-frame predictor sees
    /// the refined energies.
    pub fn decode_frame_continuing<'a>(
        &mut self,
        frame: &'a [u8],
        config: u8,
        channels: usize,
    ) -> DecodeResult<(CeltFrameAnalysis, RangeDecoder<'a>)> {
        let end_band = celt_end_band(config).ok_or_else(|| {
            DecodeError::Unsupported(format!(
                "Opus config {config} is not CELT-only; SILK/Hybrid decoding is not implemented"
            ))
        })?;
        if channels != 1 && channels != 2 {
            return Err(DecodeError::Unsupported(format!(
                "CELT channel count {channels} (only mono/stereo family-0 mapping is implemented)"
            )));
        }
        let lm = (config & 3) as usize;
        let total_bits = frame.len() as i32 * 8;
        let mut dec = RangeDecoder::new(frame);
        let mut header = CeltHeader::default();

        if frame.len() <= 1 {
            header.silence = true;
        } else {
            header.silence = dec.bit_logp(15);
        }
        if header.silence {
            // Silence: energies decay to the floor and no
            // further symbols are read. (PLC concealment is
            // a later, labelled stage; this is the signalled
            // silence path only.)
            for ch in 0..channels {
                for band in 0..NB_BANDS {
                    self.old_energies[ch][band] = (self.old_energies[ch][band] - 0.5).max(-28.0);
                }
            }
            let mut allocation = CeltAllocation::default();
            allocation.coded_bands = 0;
            let analysis = CeltFrameAnalysis {
                header,
                lm,
                channels,
                end_band,
                energies: self.old_energies,
                tf_res: [0; NB_BANDS],
                allocation,
                tell: dec.tell(),
                tell_frac: dec.tell_frac(),
            };
            return Ok((analysis, dec));
        }

        if dec.tell() + 16 <= total_bits && dec.bit_logp(1) {
            let octave = dec.uint(6);
            let period = (16 << octave) + dec.bits(4 + octave) - 1;
            let gain = dec.bits(3);
            let tapset = dec.icdf(&TAPSET_ICDF, 2);
            header.postfilter = Some((period, gain, tapset));
        }
        if lm > 0 && dec.tell() + 3 <= total_bits {
            header.transient = dec.bit_logp(3);
        }
        header.intra = if dec.tell() + 3 <= total_bits {
            dec.bit_logp(3)
        } else {
            dec.tell() >= total_bits
        };

        self.decode_coarse_energies(&mut dec, end_band, channels, lm, header.intra);
        let tf_res = decode_tf(&mut dec, end_band, lm, header.transient, total_bits);
        let spread = if dec.tell() + 4 <= total_bits {
            dec.icdf(&SPREAD_ICDF, 5)
        } else {
            2 // SPREAD_NORMAL
        };
        let mut allocation = compute_allocation(
            &mut dec,
            end_band,
            channels,
            lm,
            header.transient,
            frame.len(),
        );
        allocation.spread = spread;
        self.decode_fine_energies(&mut dec, end_band, channels, &allocation.fine_bits);

        let analysis = CeltFrameAnalysis {
            header,
            lm,
            channels,
            end_band,
            energies: self.old_energies,
            tf_res,
            allocation,
            tell: dec.tell(),
            tell_frac: dec.tell_frac(),
        };
        Ok((analysis, dec))
    }

    /// Adopt refined band energies (after
    /// [`finalise_energies`]) as the predictor state for
    /// the next frame.
    pub fn commit_energies(&mut self, energies: &[[f32; NB_BANDS]; 2]) {
        self.old_energies = *energies;
    }

    fn decode_coarse_energies(
        &mut self,
        dec: &mut RangeDecoder<'_>,
        end_band: usize,
        channels: usize,
        lm: usize,
        intra: bool,
    ) {
        let prob_model = &E_PROB_MODEL[lm][intra as usize];
        let (coef, beta) = if intra {
            (0.0, BETA_INTRA)
        } else {
            (PRED_COEF[lm], BETA_COEF[lm])
        };
        let budget = dec.storage() as i32 * 8;
        let mut prev = [0.0f32; 2];
        for band in 0..end_band {
            for ch in 0..channels {
                let remaining = budget - dec.tell();
                let qi = if remaining >= 15 {
                    let pi = 2 * band.min(20);
                    dec.laplace(
                        (prob_model[pi] as u32) << 7,
                        (prob_model[pi + 1] as i32) << 6,
                    )
                } else if remaining >= 2 {
                    let q = dec.icdf(&SMALL_ENERGY_ICDF, 2) as i32;
                    (q >> 1) ^ -(q & 1)
                } else if remaining >= 1 {
                    -(dec.bit_logp(1) as i32)
                } else {
                    -1
                };
                let q = qi as f32;
                // Prediction is clamped the way the reference
                // clamps it, so float and fixed-point states
                // cannot drift apart on corrupt input.
                let old = self.old_energies[ch][band].max(-9.0);
                let energy = (coef * old + prev[ch] + q).clamp(-28.0, 28.0);
                self.old_energies[ch][band] = energy;
                prev[ch] += q - beta * q;
            }
        }
        for ch in 0..2 {
            for band in end_band..NB_BANDS {
                self.old_energies[ch][band] = -14.0;
            }
        }
    }

    fn decode_fine_energies(
        &mut self,
        dec: &mut RangeDecoder<'_>,
        end_band: usize,
        channels: usize,
        fine_bits: &[i32; NB_BANDS],
    ) {
        let budget = dec.storage() as i32 * 8;
        for band in 0..end_band {
            let extra = fine_bits[band];
            if extra <= 0 {
                continue;
            }
            if dec.tell() + channels as i32 * extra > budget {
                continue;
            }
            for ch in 0..channels {
                let q = dec.bits(extra as u32) as f32;
                let offset = (q + 0.5) / (1 << extra) as f32 - 0.5;
                self.old_energies[ch][band] += offset;
            }
        }
    }
}

/// Final energy refinement (RFC 6716 §4.3.2): spend up to
/// `bits_left` leftover raw bits on one extra fine bit per
/// band per channel, priority 0 bands first. The PVQ stage
/// must call this after consuming the residual, with
/// `bits_left = frame_bits - dec.tell()` at that point;
/// calling it earlier would read raw bits out of order.
pub fn finalise_energies(
    dec: &mut RangeDecoder<'_>,
    energies: &mut [[f32; NB_BANDS]; 2],
    end_band: usize,
    channels: usize,
    allocation: &CeltAllocation,
    mut bits_left: i32,
) {
    for prio in 0..2 {
        for band in 0..end_band {
            if bits_left < channels as i32 {
                return;
            }
            let fine = allocation.fine_bits[band];
            if fine >= MAX_FINE_BITS || allocation.fine_priority[band] != prio {
                continue;
            }
            for ch in 0..channels {
                let q = dec.bits(1) as f32;
                energies[ch][band] += (q - 0.5) / (1 << (fine + 1)) as f32;
                bits_left -= 1;
            }
        }
    }
}

fn decode_tf(
    dec: &mut RangeDecoder<'_>,
    end_band: usize,
    lm: usize,
    transient: bool,
    total_bits: i32,
) -> [i32; NB_BANDS] {
    let mut tf_res = [0i32; NB_BANDS];
    let mut curr = 0i32;
    let mut tf_changed = false;
    let mut logp = if transient { 2 } else { 4 };
    for band in 0..end_band {
        if dec.tell() + logp <= total_bits {
            curr ^= dec.bit_logp(logp as u32) as i32;
            tf_res[band] = curr;
            tf_changed |= curr != 0;
        }
        logp = if transient { 4 } else { 5 };
    }
    let table = &TF_SELECT_TABLE[lm][transient as usize];
    let mut tf_select = 0usize;
    if tf_changed
        && table[0][curr as usize] != table[1][curr as usize]
        && dec.tell() + 1 <= total_bits
    {
        tf_select = dec.bit_logp(1) as usize;
    }
    for band in 0..end_band {
        tf_res[band] = table[tf_select][tf_res[band] as usize];
    }
    tf_res
}

/// log2 of the PVQ codebook size V(n, k), computed in the
/// log domain from the recurrence
/// V(n,k) = V(n-1,k) + V(n,k-1) + V(n-1,k-1).
pub(crate) fn log2_pvq_codebook(n: usize, k: usize) -> f64 {
    if k == 0 {
        return 0.0;
    }
    if n == 0 {
        return f64::NEG_INFINITY;
    }
    // prev[k] = log2 V(row-1, k); V(0,0)=1, V(0,k>0)=0.
    let mut prev = vec![f64::NEG_INFINITY; k + 1];
    prev[0] = 0.0;
    for _row in 1..=n {
        let mut cur = vec![f64::NEG_INFINITY; k + 1];
        cur[0] = 0.0;
        for j in 1..=k {
            let terms = [prev[j], cur[j - 1], prev[j - 1]];
            let max = terms.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            if max.is_finite() {
                let sum: f64 = terms.iter().map(|t| (t - max).exp2()).sum();
                cur[j] = max + sum.log2();
            }
        }
        prev = cur;
    }
    prev[k]
}

/// Pulse-cache maximum cost for a leaf dimension, eighth
/// bits: the largest permitted pulse count (at most 128)
/// whose PVQ codebook fits in 32 bits (cost at most 256
/// eighth bits). This is the leaf term of the cap
/// recursion below.
fn pulse_cache_max_cost(n: usize) -> i32 {
    let mut best = 0i32;
    let mut i = 0usize;
    loop {
        let k = if i < 8 {
            i
        } else {
            (8 + (i & 7)) << ((i >> 3) - 1)
        };
        if k > 128 {
            break;
        }
        if k > 0 {
            let cost = (log2_pvq_codebook(n, k) * 8.0 - 1e-9).ceil() as i32;
            if cost > 256 {
                break;
            }
            best = cost;
        }
        i += 1;
    }
    best
}

fn round_div(num: i32, den: i32) -> i32 {
    if den <= 0 {
        return 0;
    }
    if num >= 0 {
        (num + den / 2) / den
    } else {
        -((-num + den / 2) / den)
    }
}

/// Maximum useful allocation for a band, eighth bits.
/// Computed by the cap recursion of RFC 6716 §4.3.3: start
/// from the lowest-level PVQ leaf of a fully split band
/// (its pulse-cache maximum cost), then double per split
/// level adding the average split-angle cost, add the
/// joint-stereo angle cost for stereo, and finally the
/// fine-energy allocation the total implies. The result
/// is quantised through the static-cap form
/// `(cap_static + 64) * channels * bins / 4`.
fn band_caps(lm: usize, channels: usize) -> [i32; NB_BANDS] {
    // Caps depend only on (LM, channels); cache the PVQ
    // codebook-size computation across frames.
    static CACHE: std::sync::OnceLock<[[[i32; NB_BANDS]; 2]; 4]> = std::sync::OnceLock::new();
    let table = CACHE.get_or_init(|| {
        let mut table = [[[0; NB_BANDS]; 2]; 4];
        for (lm, by_channels) in table.iter_mut().enumerate() {
            for (ci, caps) in by_channels.iter_mut().enumerate() {
                for (band, cap) in caps.iter_mut().enumerate() {
                    *cap = band_cap_eighth_bits(band, lm, ci + 1);
                }
            }
        }
        table
    });
    table[lm][channels - 1]
}

fn band_cap_eighth_bits(band: usize, lm: usize, channels: usize) -> i32 {
    let range = (EBANDS[band + 1] - EBANDS[band]) as i32;
    let n = band_bins(band, lm) as i32;
    if n == 1 {
        return channels as i32 * (1 + MAX_FINE_BITS) * 8;
    }
    // Lowest split level: partition while LM != -1 and the
    // dimension exceeds 2, so the leaf is the first level
    // (from -1 upward) whose dimension is at most 2, or
    // LM = -1 for wide bands.
    let dim_at = |level: i32| -> i32 {
        if level < 0 {
            range / 2
        } else {
            range << level
        }
    };
    let mut leaf_level = -1i32;
    while leaf_level < lm as i32 && dim_at(leaf_level) <= 2 {
        leaf_level += 1;
    }
    let mut dim = dim_at(leaf_level).max(1);
    let mut max_bits = pulse_cache_max_cost(dim as usize);
    // Mono split levels: each doubling adds the average
    // theta cost. The nominal theta allocation is
    // alloc/dof + offset (see celt_synth::quant_band);
    // its measured average cost is 459/512 of nominal,
    // capped at 57 eighth bits (nominal cap 64).
    for level in (leaf_level + 1)..=(lm as i32) {
        max_bits <<= 1;
        let offset = ((LOG_N[band] + (level << 3)) >> 1) - 4;
        let dof = 2 * dim - 1;
        let qb = round_div(459 * (max_bits + dof * offset), 512 * dof - 459).min(57);
        max_bits += qb.max(0);
        dim <<= 1;
    }
    if channels == 2 {
        // Joint-stereo split angle: average cost factor
        // 487/512 (512/512 for the two-phase N=2 case,
        // whose offset is larger and dof one smaller).
        let twophase = dim == 2;
        let offset = ((LOG_N[band] + ((lm as i32) << 3)) >> 1) - if twophase { 16 } else { 4 };
        let ndof = 2 * dim - 1 - twophase as i32;
        let factor = if twophase { 512 } else { 487 };
        let cap = if twophase { 64 } else { 61 };
        let qb = round_div(factor * (max_bits + ndof * offset), 512 * ndof - factor).min(cap);
        max_bits += qb.max(0);
    }
    // Fine-energy allocation implied by the total, using
    // the same offset form as the allocation fine split.
    let offset = ((LOG_N[band] + ((lm as i32) << 3)) >> 1) - FINE_OFFSET;
    let ndof = channels as i32 * dim + (channels == 2 && dim > 2) as i32;
    let fine = round_div(max_bits + ndof * offset, (ndof - 1) << 3).clamp(0, MAX_FINE_BITS);
    max_bits += channels as i32 * fine * 8;
    let cap_static = 4 * max_bits / (channels as i32 * n) - 64;
    (cap_static + 64) * channels as i32 * n / 4
}

#[allow(clippy::too_many_arguments)]
fn compute_allocation(
    dec: &mut RangeDecoder<'_>,
    end_band: usize,
    channels: usize,
    lm: usize,
    transient: bool,
    frame_len: usize,
) -> CeltAllocation {
    let start = 0usize;
    let mut alloc = CeltAllocation::default();
    let caps = band_caps(lm, channels);
    let normc = |bits: i32| bits << (channels - 1) << lm >> 2;

    // Band boosts (RFC 6716 §4.3.3): each boost symbol costs
    // dynalloc bits for the first boost in a band, 1 bit for
    // repeats; the initial cost drops after each boosted band.
    let mut tbits = frame_len as i32 * 64; // frame size, eighth bits
    let mut dynalloc = 6i32;
    let mut skip_start = start;
    for band in start..end_band {
        let range = (EBANDS[band + 1] - EBANDS[band]) as i32;
        let quanta0 = range << (channels - 1) << lm;
        let quanta = (quanta0 << 3).min(48.max(quanta0));
        let mut loop_logp = dynalloc;
        while dec.tell_frac() + (loop_logp << 3) < tbits && alloc.boosts[band] < caps[band] {
            if !dec.bit_logp(loop_logp as u32) {
                break;
            }
            alloc.boosts[band] += quanta;
            tbits -= quanta;
            loop_logp = 1;
        }
        if alloc.boosts[band] != 0 {
            dynalloc = (dynalloc - 1).max(2);
            skip_start = band;
        }
    }

    // Allocation trim, gated on 6 bits of room.
    if dec.tell_frac() + 48 <= tbits {
        alloc.alloc_trim = dec.icdf(&TRIM_ICDF, 7);
    }

    // Remaining capacity and reservations.
    let mut total = frame_len as i32 * 64 - dec.tell_frac() - 1;
    if transient && lm >= 2 && total >= ((lm as i32 + 2) << 3) {
        alloc.anti_collapse_reserved = true;
        total -= 8;
    }
    let skip_rsv = if total >= 8 { 8 } else { 0 };
    total -= skip_rsv;
    let mut intensity_rsv = 0i32;
    let mut dual_rsv = 0i32;
    if channels == 2 {
        intensity_rsv = LOG2_FRAC_TABLE[end_band - start];
        if intensity_rsv <= total {
            total -= intensity_rsv;
            if total >= 8 {
                dual_rsv = 8;
                total -= dual_rsv;
            }
        } else {
            intensity_rsv = 0;
        }
    }
    // Tiny/corrupt frames can leave a negative budget after
    // reservations; clamp so allocation degrades to the
    // floor instead of producing negative bit counts.
    let mut budget = total.max(0);

    // Per-band thresholds and trim offsets.
    let mut thresh = [0i32; NB_BANDS];
    let mut trim_offset = [0i32; NB_BANDS];
    for band in start..end_band {
        let range = (EBANDS[band + 1] - EBANDS[band]) as i32;
        thresh[band] = (3 * range << (lm + 3) >> 4).max((channels as i32) << 3);
        let trim = alloc.alloc_trim as i32 - 5 - lm as i32;
        let scaled = range * (end_band - band - 1) as i32;
        trim_offset[band] = trim * (scaled << (lm + 3 + channels - 1)) >> 6;
        if range << lm == 1 {
            trim_offset[band] -= (channels as i32) << 3;
        }
    }
    let alloc_floor = (channels as i32) << 3;
    // Sum an allocation candidate the reference way: bands
    // are visited high-to-low; once a band meets its
    // threshold every lower band is fully allocated, bands
    // below threshold get only the floor (or nothing).
    let candidate_sum = |bits: &dyn Fn(usize) -> i32| -> i32 {
        let mut done = false;
        let mut sum = 0i32;
        for band in (start..end_band).rev() {
            let bandbits = bits(band);
            if bandbits >= thresh[band] || done {
                done = true;
                sum += bandbits.min(caps[band]);
            } else if bandbits >= alloc_floor {
                sum += alloc_floor;
            }
        }
        sum
    };

    // Bisection over static allocation quality.
    let (mut low, mut high) = (1i32, 10i32);
    while low <= high {
        let center = (low + high) >> 1;
        let sum = candidate_sum(&|band| {
            let range = (EBANDS[band + 1] - EBANDS[band]) as i32;
            let mut bandbits = normc(range * ALLOC_VECTORS[center as usize][band]);
            if bandbits != 0 {
                bandbits = (bandbits + trim_offset[band]).max(0);
            }
            bandbits + alloc.boosts[band]
        });
        if sum > budget {
            high = center - 1;
        } else {
            low = center + 1;
        }
    }
    high = low;
    low -= 1;

    let mut bits1 = [0i32; NB_BANDS];
    let mut bits2 = [0i32; NB_BANDS];
    for band in start..end_band {
        let range = (EBANDS[band + 1] - EBANDS[band]) as i32;
        bits1[band] = normc(range * ALLOC_VECTORS[low as usize][band]);
        bits2[band] = if high >= 11 {
            caps[band]
        } else {
            normc(range * ALLOC_VECTORS[high as usize][band])
        };
        if bits1[band] != 0 {
            bits1[band] = (bits1[band] + trim_offset[band]).max(0);
        }
        if bits2[band] != 0 {
            bits2[band] = (bits2[band] + trim_offset[band]).max(0);
        }
        if low != 0 {
            bits1[band] += alloc.boosts[band];
        }
        bits2[band] += alloc.boosts[band];
        bits2[band] = (bits2[band] - bits1[band]).max(0);
    }

    // Interpolation bisection between the two qualities.
    let (mut interp_low, mut interp_high) = (0i32, 1i32 << ALLOC_STEPS);
    for _ in 0..ALLOC_STEPS {
        let center = (interp_low + interp_high) >> 1;
        let sum = candidate_sum(&|band| bits1[band] + (center * bits2[band] >> ALLOC_STEPS));
        if sum > budget {
            interp_high = center;
        } else {
            interp_low = center;
        }
    }

    let mut pulses = [0i32; NB_BANDS];
    let mut allocated = 0i32;
    let mut done = false;
    for band in (start..end_band).rev() {
        let mut bandbits = bits1[band] + (interp_low * bits2[band] >> ALLOC_STEPS);
        if bandbits >= thresh[band] || done {
            done = true;
        } else {
            bandbits = if bandbits >= alloc_floor {
                alloc_floor
            } else {
                0
            };
        }
        bandbits = bandbits.min(caps[band]);
        pulses[band] = bandbits;
        allocated += bandbits;
    }

    // Band skipping: from the top band down, a band whose
    // allocation (plus its share of the leftover) reaches
    // the threshold may signal "do not skip" with one bit;
    // otherwise it is skipped and its bits are reclaimed.
    let mut coded_bands = end_band;
    loop {
        let band = coded_bands - 1;
        if band == skip_start {
            budget += skip_rsv;
            break;
        }
        let remaining = budget - allocated;
        let span = (EBANDS[band + 1] - EBANDS[start]) as i32;
        let per_coeff = remaining / span;
        let leftover = remaining - per_coeff * span;
        let range = (EBANDS[band + 1] - EBANDS[band]) as i32;
        let mut allocation = pulses[band] + per_coeff * range;
        allocation += (leftover - (EBANDS[band] - EBANDS[start]) as i32).max(0);
        if allocation >= thresh[band].max(((channels as i32) + 1) << 3) {
            if dec.bit_logp(1) {
                break;
            }
            allocated += 8;
            allocation -= 8;
        }
        allocated -= pulses[band];
        if intensity_rsv != 0 {
            allocated -= intensity_rsv;
            intensity_rsv = LOG2_FRAC_TABLE[band - start];
            allocated += intensity_rsv;
        }
        pulses[band] = if allocation >= alloc_floor {
            alloc_floor
        } else {
            0
        };
        allocated += pulses[band];
        coded_bands -= 1;
    }
    alloc.coded_bands = coded_bands;

    // Intensity / dual stereo signalling.
    alloc.intensity_band = start;
    if intensity_rsv != 0 {
        alloc.intensity_band = start + dec.uint((coded_bands + 1 - start) as u32) as usize;
    }
    if alloc.intensity_band <= start {
        budget += dual_rsv;
    } else if dual_rsv != 0 {
        alloc.dual_stereo = dec.bit_logp(1);
    }

    // Distribute the leftover over the coded bands,
    // proportionally to band width.
    let remaining = (budget - allocated).max(0);
    let span = (EBANDS[coded_bands] - EBANDS[start]) as i32;
    if span > 0 {
        let per_coeff = remaining / span;
        let mut leftover = remaining - per_coeff * span;
        for band in start..coded_bands {
            let range = (EBANDS[band + 1] - EBANDS[band]) as i32;
            let extra = leftover.min(range);
            pulses[band] += extra + per_coeff * range;
            leftover -= extra;
        }
    }

    // Fine-energy vs shape split, carrying excess bits
    // forward to the next band.
    let mut extrabits = 0i32;
    for band in start..coded_bands {
        let n = band_bins(band, lm) as i32;
        let prev_extra = extrabits;
        pulses[band] += extrabits;
        if n > 1 {
            extrabits = (pulses[band] - caps[band]).max(0);
            pulses[band] -= extrabits;
            let dof = n * channels as i32
                + (channels == 2 && n > 2 && !alloc.dual_stereo && band < alloc.intensity_band)
                    as i32;
            let temp = dof * (LOG_N[band] + ((lm as i32) << 3));
            let mut offset = (temp >> 1) - dof * FINE_OFFSET;
            if n == 2 {
                offset += dof << 1;
            }
            if pulses[band] + offset < 2 * (dof << 3) {
                offset += temp >> 2;
            } else if pulses[band] + offset < 3 * (dof << 3) {
                offset += temp >> 3;
            }
            let fine = (pulses[band] + offset + (dof << 2)) / (dof << 3);
            let max_bits = ((pulses[band] >> 3) >> (channels - 1))
                .min(MAX_FINE_BITS)
                .max(0);
            alloc.fine_bits[band] = fine.clamp(0, max_bits);
            alloc.fine_priority[band] =
                (alloc.fine_bits[band] * (dof << 3) >= pulses[band] + offset) as i32;
            pulses[band] -= alloc.fine_bits[band] << (channels - 1) << 3;
        } else {
            // Single-bin band: everything except the sign
            // bit goes to fine energy (via extrabits below).
            extrabits = (pulses[band] - alloc_floor).max(0);
            pulses[band] -= extrabits;
            alloc.fine_bits[band] = 0;
            alloc.fine_priority[band] = 1;
        }
        if extrabits > 0 {
            let fine_extra =
                (extrabits >> (channels + 2)).min(MAX_FINE_BITS - alloc.fine_bits[band]);
            alloc.fine_bits[band] += fine_extra;
            let fine_extra_eighth = fine_extra << (channels + 2);
            alloc.fine_priority[band] = (fine_extra_eighth >= extrabits - prev_extra) as i32;
            extrabits -= fine_extra_eighth;
        }
    }
    alloc.remaining_eighth_bits = extrabits;

    // Skipped bands dedicate all their bits to fine energy.
    for band in coded_bands..end_band {
        alloc.fine_bits[band] = pulses[band] >> (channels - 1) >> 3;
        pulses[band] = 0;
        alloc.fine_priority[band] = (alloc.fine_bits[band] < 1) as i32;
    }
    alloc.shape_bits = pulses;
    alloc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg_bytes(seed: u64, len: usize) -> Vec<u8> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (state >> 56) as u8
            })
            .collect()
    }

    #[test]
    fn range_decoder_init_vectors() {
        // Hand-derived from RFC 6716 §4.1.2: an all-zero
        // frame renormalises to val = 2^31-1, rng = 2^31,
        // consuming exactly 1 bit (tell_frac = 8 eighths).
        let dec = RangeDecoder::new(&[0u8; 16]);
        assert_eq!(dec.state(), (2_147_483_647, 2_147_483_648));
        assert_eq!(dec.tell(), 1);
        assert_eq!(dec.tell_frac(), 8);

        // An all-ones frame sits at the very top of the
        // range, so a fair coin (logp 1) must come up 1.
        let mut dec = RangeDecoder::new(&[0xffu8; 16]);
        assert_eq!(dec.state(), (0, 2_147_483_648));
        assert!(dec.bit_logp(1));

        // Empty frame: zero bytes are read, no panic.
        let dec = RangeDecoder::new(&[]);
        assert_eq!(dec.tell(), 1);
    }

    #[test]
    fn icdf_and_uint_stay_in_range() {
        for first in (0u8..=255).step_by(7) {
            let mut frame = vec![first];
            frame.extend_from_slice(&[0x5a; 31]);
            let mut dec = RangeDecoder::new(&frame);
            assert!(dec.icdf(&TRIM_ICDF, 7) < TRIM_ICDF.len());
            assert!(dec.icdf(&SPREAD_ICDF, 5) < SPREAD_ICDF.len());
            assert!(dec.uint(6) < 6);
            assert!(dec.uint(22) < 22);
            assert!(dec.uint(1000) < 1000);
        }
        // Extremes of the range map to extreme symbols.
        assert_eq!(RangeDecoder::new(&[0u8; 16]).uint(6), 0);
        assert_eq!(RangeDecoder::new(&[0xffu8; 16]).uint(6), 5);
    }

    #[test]
    fn raw_bits_read_from_frame_end_lsb_first() {
        let mut dec = RangeDecoder::new(&[0, 0, 0, 0b1011_0010]);
        assert_eq!(dec.bits(4), 0b0010);
        assert_eq!(dec.bits(4), 0b1011);
        // Next raw byte is the one before it.
        let mut dec = RangeDecoder::new(&[0xab, 0xcd]);
        assert_eq!(dec.bits(8), 0xcd);
        assert_eq!(dec.bits(8), 0xab);
        // Past the start: zeros, no panic.
        assert_eq!(dec.bits(8), 0);
    }

    #[test]
    fn laplace_interval_order_negative_first() {
        // Sweeping the first byte sweeps the coded value
        // through the Laplace distribution.
        let mut values = Vec::new();
        for first in 0u8..=255 {
            let mut frame = vec![first, 0x80, 0x80, 0x80];
            frame.extend_from_slice(&[0x80; 28]);
            let mut dec = RangeDecoder::new(&frame);
            values.push(dec.laplace(72 << 7, 127 << 6));
        }
        // Interval order over the coded range is
        // 0, -1, +1, -2, +2, ... (negative first per
        // magnitude), so first occurrences must appear in
        // exactly that order.
        let mut first_seen: Vec<i32> = Vec::new();
        for &v in &values {
            if !first_seen.contains(&v) {
                first_seen.push(v);
            }
        }
        assert_eq!(&first_seen[..7], &[0, -1, 1, -2, 2, -3, 3], "{values:?}");
    }

    #[test]
    fn silk_and_hybrid_configs_are_unsupported() {
        let mut state = CeltEnergyState::new();
        for config in [0u8, 11, 12, 15] {
            let err = state.decode_frame(&[0x80; 40], config, 1).unwrap_err();
            assert!(
                format!("{err:?}").contains("not CELT-only"),
                "config {config}: {err:?}"
            );
        }
    }

    #[test]
    fn tiny_frame_is_silence() {
        let mut state = CeltEnergyState::new();
        let analysis = state.decode_frame(&[0x00], 31, 1).unwrap();
        assert!(analysis.header.silence);
        assert_eq!(analysis.allocation.coded_bands, 0);
    }

    #[test]
    fn allocation_invariants_across_configs_and_rates() {
        for config in 16u8..=31 {
            for channels in [1usize, 2] {
                for &len in &[3usize, 10, 25, 60, 140, 320, 800] {
                    let frame = lcg_bytes(
                        0x9e37_79b9 ^ (config as u64) << 8 ^ (channels as u64) << 4 ^ len as u64,
                        len,
                    );
                    let mut state = CeltEnergyState::new();
                    let a = state.decode_frame(&frame, config, channels).unwrap();
                    let alloc = &a.allocation;
                    assert!((1..=a.end_band).contains(&alloc.coded_bands) || a.header.silence);
                    assert!(alloc.intensity_band <= alloc.coded_bands);
                    assert!(alloc.alloc_trim <= 10);
                    assert!(alloc.spread <= 3);
                    let mut total_eighth = 0i32;
                    for band in 0..NB_BANDS {
                        assert!(
                            (0..=8).contains(&alloc.fine_bits[band]),
                            "fine bits band {band}"
                        );
                        assert!(
                            alloc.shape_bits[band] >= 0,
                            "config {config} ch {channels} len {len} band {band}: {}",
                            alloc.shape_bits[band]
                        );
                        if band >= alloc.coded_bands {
                            assert_eq!(alloc.shape_bits[band], 0, "skipped band {band} shape");
                        }
                        total_eighth +=
                            alloc.shape_bits[band] + alloc.fine_bits[band] * channels as i32 * 8;
                        for ch in 0..channels {
                            let e = a.energies[ch][band];
                            assert!(e.is_finite() && (-28.0..=28.5).contains(&e), "energy {e}");
                        }
                    }
                    assert!(
                        total_eighth <= len as i32 * 64,
                        "config {config} ch {channels} len {len}: allocated {total_eighth} eighth bits"
                    );
                    assert!(a.tell <= len as i32 * 8 + 8, "tell {} len {len}", a.tell);
                }
            }
        }
    }

    #[test]
    fn corrupt_frames_never_panic() {
        for len in 0..48usize {
            for config in 16u8..=31 {
                let frame = lcg_bytes(0xdead_beef ^ len as u64 ^ (config as u64) << 16, len);
                let mut state = CeltEnergyState::new();
                let _ = state.decode_frame(&frame, config, 2).unwrap();
                let _ = state.decode_frame(&frame, config, 1).unwrap();
            }
        }
    }

    /// One real CELT-only frame: libopus low-delay mono
    /// 32 kbit/s, 20 ms, 440 Hz + 1244 Hz sines (generated
    /// with ffmpeg as a fixture oracle; config 31, TOC 0xf8
    /// stripped). Energies must peak in the low bands where
    /// the tones live and fall off at the top.
    const CELT_FIXTURE_FRAME_HEX: &str = concat!(
        "ad8081ab971d44a4f35ef75aea1d95ecc0c1e6e980a2608ac2931d770c78072f1e114de51b5aeb6b3623aff43910f3",
        "22d9be9fbb8149ea764d40c3f4f63ae8ccf137ee3eb61bc5a7dd9c4f31e846cceaf38ac63b51211059eda506d8b1f8",
        "f1e482ac29b826756c462a2336d4d9d732345c24a50b761fbfc722ae5f90e8fc2bb5a5c7b776ad0e0cc528603570"
    );

    fn hex_bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn real_celt_frame_energies_peak_at_tones() {
        let frame = hex_bytes(CELT_FIXTURE_FRAME_HEX);
        let mut state = CeltEnergyState::new();
        let a = state.decode_frame(&frame, 31, 1).unwrap();
        assert!(!a.header.silence);
        assert_eq!(a.lm, 3);
        assert_eq!(a.end_band, 21);
        let absolute: Vec<f32> = (0..NB_BANDS).map(|b| a.absolute_energy(0, b)).collect();
        let (peak_band, peak) = absolute
            .iter()
            .enumerate()
            .max_by(|x, y| x.1.partial_cmp(y.1).unwrap())
            .unwrap();
        assert!(
            peak_band <= 8,
            "peak band {peak_band}, energies {absolute:?}"
        );
        assert!(
            absolute[20] < peak - 2.0,
            "top band should be well below the tone peak: {absolute:?}"
        );
        assert!(a.allocation.coded_bands >= 10);
        assert!(a.tell <= frame.len() as i32 * 8);
    }

    #[test]
    fn finalise_energies_spends_leftover_bits() {
        let frame = [0x55u8; 32];
        let mut dec = RangeDecoder::new(&frame);
        let mut energies = [[0.0f32; NB_BANDS]; 2];
        let allocation = CeltAllocation::default();
        let tell_before = dec.tell();
        finalise_energies(&mut dec, &mut energies, 21, 1, &allocation, 4);
        // Four mono bands refined by a quarter coarse step
        // (fine_bits = 0: offset = (q-0.5)/2), rest untouched.
        for band in 0..4 {
            assert_eq!(energies[0][band].abs(), 0.25);
        }
        assert!(energies[0][4..].iter().all(|&e| e == 0.0));
        assert_eq!(dec.tell(), tell_before + 4);
    }

    #[test]
    fn opus_stream_is_still_not_decodable() {
        // Milestones 1-3 decode header/energies/allocation
        // only; without PVQ/IMDCT there is no PCM, and the
        // stream must keep saying so.
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone-opus.opus");
        let decoder = crate::decoder::open_decoder(&path).unwrap();
        assert!(!decoder.decodable());
        assert!(decoder.unsupported_reason().is_some());
    }
}
