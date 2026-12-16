//! Opus CELT PVQ shape decoding and IMDCT synthesis
//! (RFC 6716 §4.3.4–§4.3.7) — milestone 4 of the design in
//! `docs/OPUS_CELT_DESIGN.md`, building on the range
//! decoder / energies / allocation in [`crate::celt`]
//! (milestones 1–3).
//!
//! What is real here: bits-to-pulses conversion against the
//! PVQ codebook size V(N,K), CWRS pulse-vector decoding,
//! spreading rotations, recursive band splitting with a
//! coded split angle (theta) for both mono sub-bands and
//! stereo mid/side, TF Hadamard recombination, band
//! denormalisation by the decoded energies, the low-overlap
//! CELT window IMDCT with overlap-add across frames, and
//! de-emphasis. [`CeltDecoder`] is stateful across frames
//! (energy prediction, overlap tail, de-emphasis state).
//!
//! A first pitch post-filter is included (recursive comb,
//! RFC 6716 §4.3.7.1; transition smoothing between frames
//! is not yet modelled).
//!
//! What is not (yet): anti-collapse noise insertion (the
//! reserved bit is consumed in the right place, but
//! collapsed blocks are not refilled), spectral folding /
//! noise fill for uncoded bands (they are zero-filled),
//! PLC, and SILK/Hybrid.
//!
//! Honesty note: this produces real PCM and tracks the
//! reference decode closely on low/mid-rate mono tone
//! fixtures (correlation 0.93-0.97, SNR 8-13 dB vs FFmpeg
//! decode, 2026-12-16), but it is not yet bit-exact:
//! high-rate boosted/split bands and 20 ms (LM3) frames
//! decorrelate (correlation < 0.6), so some stage of
//! allocation / pulse-cache / partition / TF / spreading
//! is still inexact. The design doc's >40 dB gate is not
//! met; nothing here makes a stream `decodable()`, and
//! that gate must only flip for CELT-config streams after
//! the SNR check passes.

use crate::celt::{
    band_bins, finalise_energies, log2_pvq_codebook, CeltEnergyState, CeltFrameAnalysis,
    RangeDecoder, BAND_MEANS, EBANDS, LOG_N, NB_BANDS,
};
use crate::decoder::{DecodeError, DecodeResult};

/// Overlap of the CELT window in samples at 48 kHz,
/// independent of frame size (RFC 6716 §4.3.7).
pub const CELT_OVERLAP: usize = 120;
/// De-emphasis coefficient (RFC 6716 §4.3.7.2).
const DEEMPH: f32 = 0.8500061;

/// Allowed pulse counts are not every integer: the
/// reference only permits the sequence 0..=15, then steps
/// of 2, 4, 8, ... (`get_pulses` in the reference rate
/// code; RFC 6716 §4.3.4.1 notes only some K are
/// permitted per N).
pub fn get_pulses(i: usize) -> usize {
    if i < 8 {
        i
    } else {
        (8 + (i & 7)) << ((i >> 3) - 1)
    }
}

/// Cost in eighth bits of the PVQ codebook V(n, k):
/// `ceil(8 * log2 V(n,k))`.
pub fn pulses_to_bits_eighth(n: usize, k: usize) -> i32 {
    if k == 0 || n == 0 {
        return 0;
    }
    (log2_pvq_codebook(n, k) * 8.0 - 1e-9).ceil() as i32
}

/// Convert an eighth-bit allocation for an n-dimensional
/// band to a pulse count: the permitted K whose codebook
/// cost is nearest the allocation, rounding down on a tie
/// (RFC 6716 §4.3.4.1). Returns `(k, used_eighth_bits)`.
pub fn bits_to_pulses(n: usize, bits_eighth: i32) -> (usize, i32) {
    if bits_eighth <= 0 || n == 0 {
        return (0, 0);
    }
    // The pulse cache only contains permitted K up to
    // 128 whose codebook fits in 32 bits (cost at most
    // 256 eighth bits); allocations above the largest
    // cached cost return that largest K and hand the
    // excess back as extrabits in the caller. Cached per
    // dimension because this is called for every
    // (sub-)band of every frame.
    static CACHE: std::sync::OnceLock<Vec<Vec<(usize, i32)>>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        (0..=176usize)
            .map(|dim| {
                let mut entries = Vec::new();
                let mut i = 0usize;
                loop {
                    let k = get_pulses(i);
                    if k > 128 {
                        break;
                    }
                    let cost = pulses_to_bits_eighth(dim, k);
                    if cost > 256 {
                        break;
                    }
                    entries.push((k, cost));
                    i += 1;
                }
                entries
            })
            .collect()
    });
    let entries: &[(usize, i32)] = if n < cache.len() { &cache[n] } else { &[] };
    let mut best = (0usize, 0i32);
    for &(k, cost) in entries {
        if cost > bits_eighth {
            // Nearest, rounding down on a tie.
            if cost - bits_eighth < bits_eighth - best.1 {
                return (k, cost);
            }
            return best;
        }
        best = (k, cost);
    }
    if entries.is_empty() {
        // Dimension above the cached range (cannot occur
        // for CELT bands, whose largest leaf is 176):
        // fall back to a direct search.
        let mut i = 0usize;
        loop {
            let k = get_pulses(i);
            if k > 128 {
                break;
            }
            let cost = pulses_to_bits_eighth(n, k);
            if cost > 256 {
                break;
            }
            if cost > bits_eighth {
                if cost - bits_eighth < bits_eighth - best.1 {
                    return (k, cost);
                }
                return best;
            }
            best = (k, cost);
            i += 1;
        }
    }
    best
}

/// V(n, k) capped above 2^64 (codebooks are split before
/// they exceed 32 bits, so exact values beyond that are
/// never needed for index decoding).
#[cfg(test)]
fn pvq_v(n: usize, k: usize) -> u128 {
    // DP over rows: prev[j] = V(row-1, j).
    let mut prev = vec![0u128; k + 1];
    prev[0] = 1;
    for _row in 1..=n {
        let mut cur = vec![0u128; k + 1];
        cur[0] = 1;
        for j in 1..=k {
            // Cap well above the 32-bit codebook limit;
            // exact values beyond it are never needed
            // because such bands are split first.
            cur[j] = prev[j]
                .saturating_add(cur[j - 1])
                .saturating_add(prev[j - 1])
                .min(1 << 62);
        }
        prev = cur;
    }
    prev[k]
}

/// Decode one PVQ codevector (RFC 6716 §4.3.4.2) into
/// `x` (length n), scaled to norm `gain`, then apply the
/// spreading rotation for `blocks` interleaved time
/// blocks. Returns the collapse mask: bit b set when
/// block b received at least one pulse.
pub fn pvq_decode(
    dec: &mut RangeDecoder<'_>,
    x: &mut [f32],
    k: usize,
    blocks: usize,
    spread: usize,
    gain: f32,
) -> u32 {
    let n = x.len();
    if n == 0 || k == 0 {
        for v in x.iter_mut() {
            *v = 0.0;
        }
        return 0;
    }
    // V(m, j) table for m = 0..=n, j = 0..=k, capped
    // well above the 32-bit codebook limit.
    let mut v = vec![vec![0u128; k + 1]; n + 1];
    v[0][0] = 1;
    for m in 1..=n {
        v[m][0] = 1;
        for j in 1..=k {
            v[m][j] = v[m - 1][j]
                .saturating_add(v[m][j - 1])
                .saturating_add(v[m - 1][j - 1])
                .min(1 << 62);
        }
    }
    let total = v[n][k];
    let mut index = if total >= 2 {
        dec.uint_wide(total.min(1 << 32) as u64) as u128
    } else {
        0
    };
    // CWRS decoding, RFC 6716 §4.3.4.2 steps 1-5.
    let mut pulses = vec![0i32; n];
    let mut kk = k;
    for j in 0..n {
        let m = n - j;
        let v_m_k = v[m][kk];
        let v_m1_k = v[m - 1][kk];
        let mut p = (v_m1_k + v_m_k) / 2;
        let sgn: i32 = if index < p {
            1
        } else {
            index = index.saturating_sub(p);
            -1
        };
        let k0 = kk;
        p = p.saturating_sub(v_m1_k);
        while p > index && kk > 0 {
            kk -= 1;
            p = p.saturating_sub(v[m - 1][kk]);
        }
        pulses[j] = sgn * (k0 as i32 - kk as i32);
        index = index.saturating_sub(p);
    }
    let norm = pulses
        .iter()
        .map(|&p| (p as f32) * (p as f32))
        .sum::<f32>()
        .sqrt();
    let scale = if norm > 0.0 { gain / norm } else { 0.0 };
    let mut mask = 0u32;
    for (j, v) in x.iter_mut().enumerate() {
        *v = pulses[j] as f32 * scale;
        if pulses[j] != 0 && blocks > 0 {
            mask |= 1 << (j % blocks);
        }
    }
    exp_rotation(x, blocks, k, spread);
    mask
}

/// Spreading rotation (RFC 6716 §4.3.4.3). `x` holds
/// `blocks` interleaved time blocks (bin-major layout:
/// index = bin * blocks + block), so each block's vector
/// is the stride-`blocks` subsequence.
pub fn exp_rotation(x: &mut [f32], blocks: usize, k: usize, spread: usize) {
    let f_r = match spread {
        0 => return,
        1 => 15.0f32,
        2 => 10.0,
        _ => 5.0,
    };
    if blocks == 0 || x.len() < 2 * blocks {
        return;
    }
    let len = x.len() / blocks;
    if len < 2 {
        return;
    }
    let g = len as f32 / (len as f32 + f_r * k as f32);
    let theta = std::f32::consts::FRAC_PI_4 * g * g;
    let extra_stride = (len as f32).sqrt().round() as usize;
    if len >= 8 && extra_stride > 1 {
        exp_rotation1(
            x,
            len,
            blocks,
            extra_stride,
            std::f32::consts::FRAC_PI_2 - theta,
        );
    }
    exp_rotation1(x, len, blocks, 1, theta);
}

/// One N-D rotation pass: 2-D rotations between bins
/// `i` and `i + stride_bins` for every block, forward
/// then backward (RFC 6716 §4.3.4.3 order).
fn exp_rotation1(x: &mut [f32], len: usize, blocks: usize, stride_bins: usize, theta: f32) {
    let (sin, cos) = theta.sin_cos();
    let rotate = |x: &mut [f32], a: usize, b: usize| {
        let (xa, xb) = (x[a], x[b]);
        x[a] = cos * xa + sin * xb;
        x[b] = -sin * xa + cos * xb;
    };
    // Forward R(i, i+s) for i = 0..len-s, then backward
    // R(i, i+s) for i = len-2s-1 down to 0 (RFC 6716
    // §4.3.4.3 order; the last forward pair is not
    // repeated in the backward pass).
    if stride_bins == 0 || len <= stride_bins {
        return;
    }
    for block in 0..blocks {
        for i in 0..len - stride_bins {
            rotate(x, i * blocks + block, (i + stride_bins) * blocks + block);
        }
        if len > 2 * stride_bins {
            for i in (0..len - 2 * stride_bins).rev() {
                rotate(x, i * blocks + block, (i + stride_bins) * blocks + block);
            }
        }
    }
}

/// Hadamard (Haar) butterfly over `n0` points at the
/// given stride, pairing i with n0-1-i (sequency order,
/// RFC 6716 §4.3.4.5).
fn haar1(x: &mut [f32], offset: usize, n0: usize, stride: usize) {
    let s = std::f32::consts::FRAC_1_SQRT_2;
    for i in 0..n0 / 2 {
        let a = offset + i * stride;
        let b = offset + (n0 - 1 - i) * stride;
        let (xa, xb) = (x[a], x[b]);
        x[a] = (xa + xb) * s;
        x[b] = (xa - xb) * s;
    }
}

/// TF recombination after shape decoding. `x` is one
/// band in bin-major layout with `blocks` time blocks
/// and `n_per_block` bins each; `tf_change` is the
/// band's TF resolution adjustment. Positive means the
/// coded vector used fewer, longer blocks (frequency
/// resolution up): Hadamard across blocks. Negative
/// means more, shorter blocks (time resolution up):
/// Hadamard within each block's bins.
fn tf_recombine(x: &mut [f32], n_per_block: usize, blocks: usize, tf_change: i32) {
    if tf_change > 0 && blocks > 1 {
        // Frequency resolution up: Hadamard across the
        // block axis, largest group first, then halves.
        let levels: Vec<i32> = (0..tf_change.min(3)).collect();
        for level in levels {
            let group = blocks >> level;
            if group < 2 {
                break;
            }
            for bin in 0..n_per_block {
                let mut base = 0;
                while base + group <= blocks {
                    haar1(x, bin * blocks + base, group, 1);
                    base += group;
                }
            }
        }
    } else if tf_change < 0 {
        // Time resolution up: Hadamard within each block
        // over its bins, largest group first, then halves
        // (sequency order via haar1).
        let levels: Vec<i32> = (0..(-tf_change).min(3)).collect();
        for level in levels {
            let group = n_per_block >> level;
            if group < 2 {
                break;
            }
            for block in 0..blocks {
                let mut base = 0;
                while base + group <= n_per_block {
                    haar1(x, base * blocks + block, group, blocks);
                    base += group;
                }
            }
        }
    }
}

/// Number of theta steps for a split-angle allocation of
/// `qb` eighth bits. The reference quantises the angle
/// with a resolution that grows as 2^(qb/8), rounded to
/// an even step count (with a floor of 1 step = a single
/// sign-like choice between the two halves).
fn theta_steps(qb: i32) -> usize {
    if qb < 4 {
        return 1;
    }
    let qb = qb.min(64);
    // exp2 table in Q14 for the fractional eighth bits.
    const EXP2: [i32; 8] = [16384, 17867, 19484, 21247, 23170, 25268, 27554, 30048];
    let qn = ((EXP2[(qb & 7) as usize] >> (14 - (qb >> 3))) + 1) >> 1 << 1;
    (qn.max(1)) as usize
}

/// Inverse CDFs for the split angle when the step count
/// is small: the angle of a random vector concentrates
/// near pi/4, so the PDF is triangular. Indexed by
/// qn/2 - 1 for qn = 2, 4, 6, 8 (total frequency 256,
/// entry k = frequency above symbol k).
const THETA_ICDF: [&[u8]; 4] = [
    // qn=2: pdf {1,2,1}/4
    &[192, 64, 0],
    // qn=4: pdf {1,2,3,2,1}/9 scaled to 256
    &[228, 171, 85, 28, 0],
    // qn=6: pdf {1,2,3,4,3,2,1}/16
    &[240, 208, 160, 96, 48, 16, 0],
    // qn=8: pdf {1,2,3,4,5,4,3,2,1}/25 scaled to 256
    &[246, 225, 194, 153, 102, 61, 30, 9, 0],
];

/// Decode a split angle given the eighth-bit allocation
/// `qb` for the angle itself. Returns `(itheta, qn,
/// theta)` with theta in [0, pi/2]; the caller needs the
/// discrete values to detect the extreme angles (one
/// half empty) whose allocation is handed back.
fn decode_theta(dec: &mut RangeDecoder<'_>, qb: i32) -> (usize, usize, f32) {
    let qn = theta_steps(qb);
    let itheta = if qn == 1 {
        dec.bit_logp(1) as usize
    } else if qn <= 8 {
        dec.icdf(THETA_ICDF[qn / 2 - 1], 8)
    } else {
        dec.uint((qn + 1) as u32) as usize
    };
    (
        itheta,
        qn,
        itheta as f32 / qn as f32 * std::f32::consts::FRAC_PI_2,
    )
}

/// Context shared by the recursive band decoder.
struct BandCtx<'x, 'a> {
    dec: &'x mut RangeDecoder<'a>,
    spread: usize,
    /// Eighth bits handed back from sub-bands that could
    /// not use their allocation (cap overflow).
    extrabits: i32,
}

/// Recursive band shape decoder (RFC 6716 §4.3.4.4).
///
/// `x` (and `y` for joint stereo) hold one band each in
/// bin-major layout: `n_per_block * blocks` coefficients.
/// `lm_level` is the split level of this (sub-)band: the
/// frame LM at the top, decremented on each mono split,
/// reaching -1 at the lowest-level PVQ leaf. `band_alloc`
/// is the eighth-bit allocation for the whole (sub-)band
/// (both channels when `y` is present), `remaining_bits`
/// the eighth bits left in the frame at entry (including
/// this allocation), `scale` the accumulated partition
/// gain, and `top` whether this is a whole band. Unused
/// allocation at every level is handed back as extrabits;
/// the caller folds it into the running balance. Returns
/// the collapse mask for `x` (and,
/// via `mask_y`, for `y`).
#[allow(clippy::too_many_arguments)]
fn quant_band(
    ctx: &mut BandCtx<'_, '_>,
    x: &mut [f32],
    y: Option<&mut [f32]>,
    band: usize,
    ntot: usize,
    k: usize,
    blocks: usize,
    lm_level: i32,
    gain: bool,
    fill: bool,
    tf_change: i32,
    remaining_bits: i32,
    band_alloc: i32,
    scale: f32,
    _top: bool,
    mask_y: &mut u32,
) -> u32 {
    debug_assert_eq!(x.len(), ntot);
    let n_per_block = ntot / blocks.max(1);
    if k == 0 || band_alloc <= 0 {
        // No pulses: zero fill (folding/noise fill is a
        // labelled follow-up; see module docs). The
        // unspent allocation is handed back as extrabits
        // for later bands.
        for v in x.iter_mut() {
            *v = 0.0;
        }
        if let Some(y) = y {
            for v in y.iter_mut() {
                *v = 0.0;
            }
        }
        *mask_y = 0;
        if band_alloc > 0 {
            ctx.extrabits += band_alloc;
        }
        let _ = fill;
        return 0;
    }
    if ntot == 1 {
        // Single coefficient: one raw sign bit per
        // channel present.
        let sign = ctx.dec.bits(1);
        x[0] = if sign == 1 { -scale } else { scale };
        let mut consumed = 8;
        if let Some(y) = y {
            let sign_y = ctx.dec.bits(1);
            let mid = x[0];
            let side = if sign_y == 1 { -scale } else { scale };
            x[0] = mid + side;
            y[0] = mid - side;
            *mask_y = 1;
            consumed = 16;
        }
        if band_alloc > consumed {
            ctx.extrabits += band_alloc - consumed;
        }
        return 1;
    }

    let stereo = y.is_some();
    // Split decision: joint stereo always partitions
    // mid/side first. A mono (sub-)band partitions only
    // when its allocation exceeds the 32-bit PVQ
    // codebook limit (256 eighth bits), per RFC 6716
    // §4.3.4.4; below that the whole (sub-)band is one
    // PVQ leaf. The lm_level > -1 guard bounds the
    // recursion to at most LM+1 mono splits.
    let want_split = stereo || (band_alloc > 256 && ntot > 2 && lm_level > -1);
    if !want_split {
        let mask = pvq_decode(ctx.dec, x, k, blocks, ctx.spread, scale);
        // TF recombination is applied once per band by
        // the caller, over the whole band, not per leaf.
        let _ = tf_change;
        *mask_y = 0;
        let excess = band_alloc - pulses_to_bits_eighth(ntot, k);
        if excess > 0 {
            ctx.extrabits += excess;
        }
        return mask;
    }

    // Partition: decode the split angle, divide the
    // remaining allocation between the two halves, and
    // recurse. The nominal theta allocation is the
    // allocation per degree of freedom plus an offset
    // of 4*log2(N)-4 eighth bits (larger offset for the
    // two-phase stereo N=2 case), capped at 64; this is
    // the same form the allocation caps are built from.
    let dim_half = if stereo { ntot } else { ntot / 2 };
    let dof = if stereo {
        if ntot == 2 {
            2
        } else {
            2 * ntot as i32 - 1
        }
    } else {
        ntot as i32 - 1
    };
    let offset = ((LOG_N[band] + (lm_level << 3)) >> 1) - if stereo && ntot == 2 { 16 } else { 4 };
    let qb = (band_alloc / dof.max(1) + offset).clamp(0, 64);
    let coded = gain && remaining_bits >= 2;
    let tell_before = ctx.dec.tell_frac();
    let (itheta, qn, theta) = if coded {
        decode_theta(ctx.dec, qb)
    } else if stereo {
        (0, 1, 0.0)
    } else {
        (1, 2, std::f32::consts::FRAC_PI_4)
    };
    let qalloc = if coded {
        (ctx.dec.tell_frac() - tell_before).max(0)
    } else {
        0
    };
    let (sin_t, cos_t) = theta.sin_cos();
    let (mid_gain, side_gain) = (cos_t, sin_t);

    // Bit split between halves: the allocation left
    // after the angle's actual cost, divided with a
    // difference proportional to the bins per block and
    // the log gain ratio.
    let avail = (band_alloc - qalloc).max(0);
    let delta = if mid_gain > 0.0 && side_gain > 0.0 {
        ((n_per_block as f32 - 1.0) * (mid_gain / side_gain).log2()).round() as i32
    } else {
        0
    };
    let mut mbits = ((avail + delta) / 2).clamp(0, avail);
    let mut sbits = avail - mbits;
    if coded && itheta == 0 {
        // Side half is empty; its allocation is handed
        // back for later bands.
        ctx.extrabits += sbits;
        sbits = 0;
    } else if coded && itheta == qn {
        ctx.extrabits += mbits;
        mbits = 0;
    }
    let (k1, _used1) = bits_to_pulses(dim_half, mbits);
    let (k2, _used2) = bits_to_pulses(dim_half, sbits);
    let remaining_first = remaining_bits - qalloc;
    let extrabits_before = ctx.extrabits;

    if let Some(y) = y {
        // Joint stereo: x = mid, y = side, then
        // recombine L = mid + side, R = mid - side.
        let mut dummy = 0u32;
        let mid_mask = quant_band(
            ctx,
            x,
            None,
            band,
            ntot,
            k1,
            blocks,
            lm_level,
            true,
            fill,
            tf_change,
            remaining_first,
            mbits,
            scale * mid_gain,
            false,
            &mut dummy,
        );
        let remaining_second = remaining_first - mbits + (ctx.extrabits - extrabits_before);
        let side_mask = quant_band(
            ctx,
            y,
            None,
            band,
            ntot,
            k2,
            blocks,
            lm_level,
            true,
            fill,
            tf_change,
            remaining_second,
            sbits,
            scale * side_gain,
            false,
            &mut dummy,
        );
        for i in 0..ntot {
            let (m, sd) = (x[i], y[i]);
            x[i] = m + sd;
            y[i] = m - sd;
        }
        *mask_y = mid_mask | side_mask;
        mid_mask | side_mask
    } else {
        // Mono split into lower/upper frequency halves.
        // Bin-major layout makes the halves contiguous.
        let half = ntot / 2;
        let (x_lo, x_hi) = x.split_at_mut(half);
        let mut dummy = 0u32;
        let mask_lo = quant_band(
            ctx,
            x_lo,
            None,
            band,
            half,
            k1,
            blocks,
            lm_level - 1,
            true,
            fill,
            tf_change,
            remaining_first,
            mbits,
            scale * mid_gain,
            false,
            &mut dummy,
        );
        let remaining_second = remaining_first - mbits + (ctx.extrabits - extrabits_before);
        let mask_hi = quant_band(
            ctx,
            x_hi,
            None,
            band,
            half,
            k2,
            blocks,
            lm_level - 1,
            true,
            fill,
            tf_change,
            remaining_second,
            sbits,
            scale * side_gain,
            false,
            &mut dummy,
        );
        *mask_y = 0;
        mask_lo | mask_hi
    }
}

/// Decode all band shapes for one frame into normalized
/// spectra `spec[ch][bin]` (bin-major, `120<<lm` bins).
/// Returns collapse masks per channel per band and the
/// total extrabits handed back by sub-bands.
fn quant_all_bands(
    dec: &mut RangeDecoder<'_>,
    analysis: &CeltFrameAnalysis,
    frame_len: usize,
    spec: &mut [Vec<f32>; 2],
) -> ([[u32; NB_BANDS]; 2], i32) {
    let lm = analysis.lm;
    let channels = analysis.channels;
    let end = analysis.end_band;
    let alloc = &analysis.allocation;
    let blocks = if analysis.header.transient {
        1usize << lm
    } else {
        1
    };
    let mut ctx = BandCtx {
        dec,
        spread: alloc.spread,
        extrabits: 0,
    };
    let mut masks = [[0u32; NB_BANDS]; 2];
    let mut balance: i32 = 0;
    let mut total_extrabits: i32 = 0;
    // Eighth bits left in the frame for the residual and
    // final refinement, anti-collapse bit excluded.
    let mut remaining_bits = frame_len as i32 * 64
        - ctx.dec.tell_frac()
        - if alloc.anti_collapse_reserved { 8 } else { 0 };
    for band in 0..end {
        let ntot = band_bins(band, lm);
        let offset = EBANDS[band] << lm;
        let coded = band < alloc.coded_bands;
        let fill = !coded;
        // Balance adjustment (RFC 6716 §4.3.4.1): a
        // third of the accumulated balance, half before
        // the last coded band, all of it on the last.
        let adj = if !coded {
            0
        } else if band + 1 == alloc.coded_bands {
            balance
        } else if band + 2 == alloc.coded_bands {
            balance / 2
        } else {
            balance / 3
        };
        let bits = (alloc.shape_bits[band] + adj)
            .max(0)
            .min(remaining_bits.max(0));
        ctx.extrabits = 0;
        let mut mask_y = 0u32;
        if channels == 2 && band < alloc.intensity_band && !alloc.dual_stereo {
            // Joint mid/side stereo.
            let (k, used) = bits_to_pulses(ntot, bits);
            let (spec0, spec1) = spec.split_at_mut(1);
            let x = &mut spec0[0][offset..offset + ntot];
            let y = &mut spec1[0][offset..offset + ntot];
            let mask = quant_band(
                &mut ctx,
                x,
                Some(y),
                band,
                ntot,
                k,
                blocks,
                lm as i32,
                true,
                fill,
                analysis.tf_res[band],
                remaining_bits,
                bits,
                1.0,
                true,
                &mut mask_y,
            );
            masks[0][band] = mask;
            masks[1][band] = mask_y;
            for ch in 0..2 {
                let x = &mut spec[ch][offset..offset + ntot];
                tf_recombine(x, ntot / blocks, blocks, analysis.tf_res[band]);
            }
            balance += alloc.shape_bits[band] - bits + ctx.extrabits;
            let _ = used;
        } else if channels == 2 && band < alloc.intensity_band && alloc.dual_stereo {
            // Dual stereo: independent shapes, half the
            // allocation each.
            let half_bits = bits / 2;
            let (k, used) = bits_to_pulses(ntot, half_bits);
            for ch in 0..2 {
                let remaining_ch = remaining_bits - ch as i32 * half_bits + ctx.extrabits;
                let x = &mut spec[ch][offset..offset + ntot];
                let mask = quant_band(
                    &mut ctx,
                    x,
                    None,
                    band,
                    ntot,
                    k,
                    blocks,
                    lm as i32,
                    true,
                    fill,
                    analysis.tf_res[band],
                    remaining_ch,
                    half_bits,
                    1.0,
                    true,
                    &mut mask_y,
                );
                masks[ch][band] = mask;
                let x = &mut spec[ch][offset..offset + ntot];
                tf_recombine(x, ntot / blocks, blocks, analysis.tf_res[band]);
            }
            balance += alloc.shape_bits[band] - bits + ctx.extrabits;
            let _ = used;
        } else {
            // Mono, or intensity stereo (one shape copied
            // to both channels; denormalisation by each
            // channel's own energy forms the image).
            let (k, used) = bits_to_pulses(ntot, bits);
            let x = &mut spec[0][offset..offset + ntot];
            let mask = quant_band(
                &mut ctx,
                x,
                None,
                band,
                ntot,
                k,
                blocks,
                lm as i32,
                true,
                fill,
                analysis.tf_res[band],
                remaining_bits,
                bits,
                1.0,
                true,
                &mut mask_y,
            );
            masks[0][band] = mask;
            {
                let x = &mut spec[0][offset..offset + ntot];
                tf_recombine(x, ntot / blocks, blocks, analysis.tf_res[band]);
            }
            if channels == 2 {
                let (spec0, spec1) = spec.split_at_mut(1);
                spec1[0][offset..offset + ntot].copy_from_slice(&spec0[0][offset..offset + ntot]);
                masks[1][band] = mask;
            }
            balance += alloc.shape_bits[band] - bits + ctx.extrabits;
            let _ = used;
        }
        remaining_bits -= bits - ctx.extrabits;
        total_extrabits += ctx.extrabits;
    }
    (masks, total_extrabits)
}

/// Denormalise one channel's spectrum in place: each
/// band's unit-norm shape scaled by the decoded band
/// energy (RFC 6716 §4.3.6). Energies are log2-domain
/// relative to [`BAND_MEANS`]; the gain restores the
/// MDCT-domain magnitude the IMDCT expects.
fn denormalise(spec: &mut [f32], energies: &[f32; NB_BANDS], end_band: usize, lm: usize) {
    for band in 0..end_band {
        let ntot = band_bins(band, lm);
        let offset = EBANDS[band] << lm;
        // Absolute log2 band energy is the decoded
        // relative energy plus the band mean; the MDCT
        // magnitude scale carries a frame-size factor
        // (1<<lm) and a constant 1/512, matching the
        // encoder's energy normalisation against the
        // IMDCT kernel scale below.
        let gain = (energies[band] + BAND_MEANS[band]).exp2() * (1usize << lm) as f32 / 512.0;
        for v in &mut spec[offset..offset + ntot] {
            *v *= gain;
        }
    }
    // Bins at/above the coded range stay zero.
    let coded = (EBANDS[end_band] << lm).min(spec.len());
    for v in &mut spec[coded..] {
        *v = 0.0;
    }
}

/// CELT window sample n of the 240-sample basic window
/// (RFC 6716 §4.3.7): sin(pi/2 * sin^2(pi (n+1/2)/240)).
pub fn celt_window(n: usize) -> f32 {
    let s = (std::f32::consts::PI * (n as f32 + 0.5) / 240.0).sin();
    (std::f32::consts::FRAC_PI_2 * s * s).sin()
}

/// Inverse MDCT of one block: `spec` holds `m` bins
/// (stride `stride` in bin-major layout), output is the
/// `m` frame samples plus the 120-sample overlap tail
/// for the next frame, added to `tail_in` on the first
/// 120 samples. Direct O(m^2) kernel; m <= 960 and the
/// crate already accepts direct kernels (Vorbis), with
/// an FFT version as future work.
fn imdct_block(
    spec: &[f32],
    offset: usize,
    stride: usize,
    m: usize,
    tail_in: &[f32; CELT_OVERLAP],
    out: &mut [f32],
    tail_out: &mut [f32; CELT_OVERLAP],
) {
    // Window support starts at (m-120)/2 in the 2m-long
    // IMDCT output; the frame samples are the m outputs
    // from there, the tail is the next 120.
    let start = (m - CELT_OVERLAP) / 2;
    let total = m + CELT_OVERLAP;
    let mut y = vec![0.0f32; total];
    let scale = 2.0 / m as f32;
    for (i, yi) in y.iter_mut().enumerate() {
        let n = start + i;
        // cos(pi/m * (n+1/2+m/2) * (k+1/2)) over k by
        // complex rotation recurrence: one trig pair per
        // output sample instead of per (sample, bin).
        let step = std::f64::consts::PI / m as f64 * (n as f64 + 0.5 + m as f64 / 2.0);
        let (sin_step, cos_step) = step.sin_cos();
        let (mut sin_cur, mut cos_cur) = (step * 0.5).sin_cos();
        let mut acc = 0.0f64;
        for k in 0..m {
            let xk = spec[offset + k * stride] as f64;
            if xk != 0.0 {
                acc += xk * cos_cur;
            }
            let next_cos = cos_cur * cos_step - sin_cur * sin_step;
            sin_cur = sin_cur * cos_step + cos_cur * sin_step;
            cos_cur = next_cos;
        }
        // Low-overlap window: rising over the first 120
        // support samples, flat, falling over the last
        // 120 (which are exactly the tail).
        let w = if i < CELT_OVERLAP {
            celt_window(i)
        } else if i >= m {
            celt_window(CELT_OVERLAP - 1 - (i - m))
        } else {
            1.0
        };
        *yi = acc as f32 * scale * w;
    }
    for i in 0..m.min(out.len()) {
        out[i] = y[i] + if i < CELT_OVERLAP { tail_in[i] } else { 0.0 };
    }
    tail_out.copy_from_slice(&y[m..m + CELT_OVERLAP]);
}

/// Stateful CELT decoder producing interleaved f32 PCM
/// at 48 kHz. One instance per stream; `channels` is
/// the stream channel count (1 or 2, mapping family 0).
pub struct CeltDecoder {
    channels: usize,
    energy: CeltEnergyState,
    overlap: [[f32; CELT_OVERLAP]; 2],
    deemph: [f32; 2],
    postfilter_history: [Vec<f32>; 2],
    /// Diagnostics from the most recent frame: range
    /// decoder bit consumption vs frame size, and the
    /// extrabits handed back by the residual stage.
    pub last_tell: i32,
    pub last_frame_bits: i32,
    pub last_extrabits: i32,
    pub last_analysis: Option<CeltFrameAnalysis>,
    pub last_spec: [Vec<f32>; 2],
}

impl CeltDecoder {
    pub fn new(channels: usize) -> DecodeResult<Self> {
        if channels != 1 && channels != 2 {
            return Err(DecodeError::Unsupported(format!(
                "CELT channel count {channels} (only mono/stereo family-0 mapping is implemented)"
            )));
        }
        Ok(CeltDecoder {
            channels,
            energy: CeltEnergyState::new(),
            overlap: [[0.0; CELT_OVERLAP]; 2],
            deemph: [0.0; 2],
            postfilter_history: [vec![0.0; 1024], vec![0.0; 1024]],
            last_tell: 0,
            last_frame_bits: 0,
            last_extrabits: 0,
            last_analysis: None,
            last_spec: [Vec::new(), Vec::new()],
        })
    }

    pub fn reset(&mut self) {
        self.energy.reset();
        self.overlap = [[0.0; CELT_OVERLAP]; 2];
        self.deemph = [0.0; 2];
        self.postfilter_history = [vec![0.0; 1024], vec![0.0; 1024]];
    }

    /// Decode one CELT frame (bytes after the TOC, as
    /// split by [`crate::opus::parse_opus_packet`]) to
    /// interleaved PCM. `coded_channels` is the packet's
    /// stereo flag as a count; a mono packet in a stereo
    /// stream is duplicated to both channels.
    pub fn decode_frame(
        &mut self,
        frame: &[u8],
        config: u8,
        coded_channels: usize,
    ) -> DecodeResult<Vec<f32>> {
        let coded_channels = coded_channels.clamp(1, 2);
        let (mut analysis, mut dec) =
            self.energy
                .decode_frame_continuing(frame, config, coded_channels)?;
        let lm = analysis.lm;
        let frame_samples = 120usize << lm;
        let mut spec: [Vec<f32>; 2] = [vec![0.0; frame_samples], vec![0.0; frame_samples]];
        let mut extrabits = 0;
        if !analysis.header.silence {
            let (_masks, extra) = quant_all_bands(&mut dec, &analysis, frame.len(), &mut spec);
            extrabits = extra;
            // Anti-collapse bit (reserved during
            // allocation) is read after the residual,
            // before final energy refinement. Noise
            // insertion for collapsed blocks is a
            // labelled follow-up (milestone 5).
            if analysis.allocation.anti_collapse_reserved {
                let _anti_collapse_on = dec.bits(1);
            }
            let bits_left = frame.len() as i32 * 8 - dec.tell();
            finalise_energies(
                &mut dec,
                &mut analysis.energies,
                analysis.end_band,
                coded_channels,
                &analysis.allocation,
                bits_left,
            );
            self.energy.commit_energies(&analysis.energies);
        }
        self.last_tell = dec.tell();
        self.last_frame_bits = frame.len() as i32 * 8;
        self.last_extrabits = extrabits;

        // Denormalise + IMDCT per coded channel.
        let blocks = if analysis.header.transient {
            1usize << lm
        } else {
            1
        };
        let block_samples = frame_samples / blocks;
        let mut pcm: [Vec<f32>; 2] = [vec![0.0; frame_samples], vec![0.0; frame_samples]];
        for ch in 0..coded_channels {
            if !analysis.header.silence {
                denormalise(&mut spec[ch], &analysis.energies[ch], analysis.end_band, lm);
            }
            for b in 0..blocks {
                let mut tail_out = [0.0f32; CELT_OVERLAP];
                let out_slice = &mut pcm[ch][b * block_samples..(b + 1) * block_samples];
                imdct_block(
                    &spec[ch],
                    b,
                    blocks,
                    block_samples,
                    &self.overlap[ch],
                    out_slice,
                    &mut tail_out,
                );
                self.overlap[ch] = tail_out;
            }
            // Pitch post-filter (RFC 6716 §4.3.7.1),
            // before de-emphasis. Transition smoothing
            // between frames is not yet modelled; the
            // comb itself uses the signalled period,
            // gain and tapset with per-channel history.
            {
                let (period, gain, tapset) = analysis
                    .header
                    .postfilter
                    .map(|(p, g, t)| (p, 3.0 * (g as f32 + 1.0) / 32.0, t))
                    .unwrap_or((0, 0.0, 0));
                const TAPSETS: [[f32; 3]; 3] = [
                    [0.3066406250, 0.2170410156, 0.1296386719],
                    [0.4638671875, 0.2680664062, 0.0],
                    [0.7998046875, 0.1000976562, 0.0],
                ];
                let taps = TAPSETS[tapset.min(2)];
                let history = &mut self.postfilter_history[ch];
                for v in pcm[ch].iter_mut() {
                    let y = if period >= 15 && gain > 0.0 {
                        let n = history.len();
                        let at = |lag: i32| history[(n as i32 - lag) as usize];
                        *v + gain
                            * (taps[0] * at(period as i32)
                                + taps[1] * (at(period as i32 - 1) + at(period as i32 + 1))
                                + taps[2] * (at(period as i32 - 2) + at(period as i32 + 2)))
                    } else {
                        *v
                    };
                    *v = y;
                    // Recursive comb: history holds output
                    // samples y(n), per RFC 6716 §4.3.7.1.
                    history.push(y);
                }
                let excess = history.len() - 1024;
                history.drain(..excess);
            }
            // De-emphasis.
            let mut state = self.deemph[ch];
            for v in pcm[ch].iter_mut() {
                *v += DEEMPH * state;
                state = *v;
            }
            self.deemph[ch] = state;
        }
        if self.channels == 2 && coded_channels == 1 {
            pcm[1] = pcm[0].clone();
            self.overlap[1] = self.overlap[0];
            self.deemph[1] = self.deemph[0];
            self.postfilter_history[1] = self.postfilter_history[0].clone();
        }
        self.last_spec = spec;
        self.last_analysis = Some(analysis);
        // Interleave.
        let mut out = Vec::with_capacity(frame_samples * self.channels);
        for i in 0..frame_samples {
            for ch in 0..self.channels {
                out.push(pcm[ch][i]);
            }
        }
        Ok(out)
    }

    /// Decode a whole Opus packet (TOC + frames) whose
    /// config is CELT. SILK/Hybrid packets are an honest
    /// `Unsupported` naming the mode.
    pub fn decode_packet(&mut self, packet: &[u8]) -> DecodeResult<Vec<f32>> {
        let parsed = crate::opus::parse_opus_packet(packet)?;
        if !parsed.is_celt() {
            return Err(DecodeError::Unsupported(format!(
                "Opus {} packet (config {}) is not CELT-only; SILK/Hybrid decoding is not implemented",
                parsed.mode.label(),
                parsed.config
            )));
        }
        let coded_channels = if parsed.stereo { 2 } else { 1 };
        let mut out = Vec::new();
        for range in &parsed.frames {
            let pcm = self.decode_frame(&packet[range.clone()], parsed.config, coded_channels)?;
            out.extend_from_slice(&pcm);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulses_sequence_and_bits_roundtrip() {
        assert_eq!(get_pulses(0), 0);
        assert_eq!(get_pulses(7), 7);
        assert_eq!(get_pulses(8), 8);
        assert_eq!(get_pulses(15), 15);
        assert_eq!(get_pulses(16), 16);
        assert_eq!(get_pulses(17), 18);
        assert_eq!(get_pulses(24), 32);
        // V(1,K) = 2 for K>=1 (sign only): 1 bit.
        assert_eq!(pulses_to_bits_eighth(1, 1), 8);
        // V(N,1) = 2N.
        assert_eq!(pulses_to_bits_eighth(8, 1), 32);
        assert_eq!(pulses_to_bits_eighth(8, 0), 0);
        // bits_to_pulses picks the nearest permitted K.
        for n in [2usize, 4, 8, 16, 32, 88] {
            let mut prev_k = 0;
            for bits in (0..=256).step_by(8) {
                let (k, used) = bits_to_pulses(n, bits);
                assert!(k >= prev_k, "n={n} bits={bits} k={k} prev={prev_k}");
                assert_eq!(used, pulses_to_bits_eighth(n, k));
                prev_k = k;
            }
        }
        assert_eq!(bits_to_pulses(8, 0), (0, 0));
    }

    #[test]
    fn pvq_codebook_sizes() {
        // V(N,0)=1, V(N,1)=2N, V(2,K)=4K, V(3,2)=18.
        assert_eq!(pvq_v(8, 0), 1);
        assert_eq!(pvq_v(8, 1), 16);
        assert_eq!(pvq_v(2, 5), 20);
        assert_eq!(pvq_v(3, 2), 18);
        assert_eq!(pvq_v(1, 7), 2);
    }

    #[test]
    fn window_power_complementary() {
        for n in 0..CELT_OVERLAP {
            let a = celt_window(n);
            let b = celt_window(CELT_OVERLAP - 1 - n);
            assert!((a * a + b * b - 1.0).abs() < 1e-5, "n={n} a={a} b={b}");
        }
        assert!(celt_window(0) < 0.01);
        assert!(celt_window(CELT_OVERLAP - 1) > 0.99);
    }

    #[test]
    fn imdct_overlap_add_perfect_reconstruction() {
        // Forward MDCT (test-side, same window/support
        // convention) -> IMDCT overlap-add must reproduce
        // the input in the steady state for every frame
        // size. This pins the IMDCT phase, window and
        // tail handling independently of the bitstream.
        for &m in &[120usize, 240, 480, 960] {
            let frames = 6;
            let total = m * frames;
            let input: Vec<f32> = (0..total)
                .map(|i| {
                    let t = i as f32 / 48000.0;
                    0.3 * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
                        + 0.2 * (2.0 * std::f32::consts::PI * 1244.0 * t).sin()
                })
                .collect();
            let start = (m - CELT_OVERLAP) / 2;
            let mut tail = [0.0f32; CELT_OVERLAP];
            let mut output = vec![0.0f32; total];
            for f in 0..frames {
                // Windowed segment of length 2m centred on
                // this frame: support [f*m-start, ...).
                let mut spec = vec![0.0f32; m];
                for (k, sk) in spec.iter_mut().enumerate() {
                    let mut acc = 0.0f64;
                    for n in 0..2 * m {
                        let idx = f as i64 * m as i64 - start as i64 + n as i64;
                        let x = if idx >= 0 && (idx as usize) < total {
                            input[idx as usize] as f64
                        } else {
                            0.0
                        };
                        let i = n as i64 - start as i64;
                        let w = if i < 0 || i >= (m + CELT_OVERLAP) as i64 {
                            0.0
                        } else if i < CELT_OVERLAP as i64 {
                            celt_window(i as usize) as f64
                        } else if i >= m as i64 {
                            celt_window(CELT_OVERLAP - 1 - (i as usize - m)) as f64
                        } else {
                            1.0
                        };
                        let phase = std::f64::consts::PI / m as f64
                            * (n as f64 + 0.5 + m as f64 / 2.0)
                            * (k as f64 + 0.5);
                        acc += w * x * phase.cos();
                    }
                    *sk = acc as f32;
                }
                let mut tail_out = [0.0f32; CELT_OVERLAP];
                imdct_block(
                    &spec,
                    0,
                    1,
                    m,
                    &tail,
                    &mut output[f * m..(f + 1) * m],
                    &mut tail_out,
                );
                tail = tail_out;
            }
            // Steady state: frames 2..4 (away from edges).
            let mut max_err = 0.0f32;
            for i in 2 * m..4 * m {
                max_err = max_err.max((output[i] - input[i]).abs());
            }
            assert!(max_err < 0.02, "m={m} max_err={max_err}");
        }
    }

    #[test]
    fn theta_steps_grow_with_allocation() {
        assert_eq!(theta_steps(0), 1);
        assert_eq!(theta_steps(3), 1);
        assert!(theta_steps(8) >= 2);
        assert!(theta_steps(16) >= 4);
        assert!(theta_steps(32) >= 8);
        assert!(theta_steps(64) > theta_steps(32));
    }

    #[test]
    fn silk_packet_is_unsupported_not_silence() {
        let mut dec = CeltDecoder::new(2).unwrap();
        // Config 9 (SILK WB), stereo, code 0.
        let packet = [(9 << 3) | 0x04, 1, 2, 3];
        let err = dec.decode_packet(&packet).unwrap_err();
        assert!(format!("{err:?}").contains("SILK"), "{err:?}");
    }

    #[test]
    fn corrupt_celt_frames_never_panic() {
        for config in 16u8..=31 {
            for len in 0..64usize {
                let mut state = 0x1234_5678u64 ^ (config as u64) << 8 ^ len as u64;
                let frame: Vec<u8> = (0..len)
                    .map(|_| {
                        state = state
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        (state >> 56) as u8
                    })
                    .collect();
                let mut dec = CeltDecoder::new(2).unwrap();
                let pcm = dec.decode_frame(&frame, config, 2).unwrap();
                assert!(pcm.iter().all(|v| v.is_finite()));
                let mut dec = CeltDecoder::new(1).unwrap();
                let pcm = dec.decode_frame(&frame, config, 1).unwrap();
                assert!(pcm.iter().all(|v| v.is_finite()));
            }
        }
    }
}
