//! H.264 picture reconstruction stages (ITU-T H.264 §8.3
//! intra prediction, §8.5 transform scaling / inverse
//! transform, §8.7 deblocking) for 8-bit 4:2:0 pictures.
//!
//! This module reconstructs I-slice pictures from the
//! macroblock layers already parsed by [`crate::h264`]
//! (CAVLC and CABAC). It is not a full video decoder:
//! inter prediction / motion compensation and B slices are
//! not implemented, so P/B pictures are refused by name,
//! and H.264 playback stays indexed-only until a later
//! stage wires reconstructed frames into the player.
//! Custom scaling lists are refused (the SPS/PPS parser
//! records their presence but not their values, and
//! reconstruction with the default lists would be wrong).

/// Neighbouring reconstructed samples for intra prediction
/// (§8.3.1.1 / §8.3.2.2.1 / §8.3.3.1 / §8.3.4.1).
///
/// `top` holds p[0..16, -1] (the first `size` entries are
/// the samples above the block, the rest are the
/// above-right samples), `left` holds p[-1, 0..16], and
/// `corner` is p[-1, -1]. Availability flags describe the
/// block-edge samples as a whole, matching the spec's
/// picture/slice-boundary availability model; the
/// above-right samples have their own flag because they
/// can be unavailable (right picture edge, or a
/// not-yet-decoded macroblock) while `top` is available,
/// in which case the spec substitutes p[size-1, -1].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntraNeighbours {
    pub top: [u8; 16],
    pub left: [u8; 16],
    pub corner: u8,
    pub top_available: bool,
    pub left_available: bool,
    pub corner_available: bool,
    pub top_right_available: bool,
}

impl IntraNeighbours {
    /// All neighbours unavailable (picture corner): DC
    /// prediction yields 128, other modes are not signalled
    /// by a conforming encoder here.
    pub fn none() -> Self {
        Self {
            top: [128; 16],
            left: [128; 16],
            corner: 128,
            top_available: false,
            left_available: false,
            corner_available: false,
            top_right_available: false,
        }
    }

    /// Top row with above-right substitution applied for a
    /// block of `size`: entries at and beyond `size` are
    /// p[size-1, -1] when the above-right samples are
    /// unavailable (§8.3.1.2 / §8.3.2.2.1).
    fn top_substituted(&self, size: usize) -> [u8; 16] {
        let mut top = self.top;
        if !self.top_right_available {
            for t in top.iter_mut().skip(size) {
                *t = self.top[size - 1];
            }
        }
        top
    }
}

fn clip1(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// The 4x4 / 8x8 directional modes share one shape
/// (§8.3.1.2 and §8.3.2.2): modes 0..=8 are Vertical,
/// Horizontal, DC, Diagonal_Down_Left,
/// Diagonal_Down_Right, Vertical_Right, Horizontal_Down,
/// Vertical_Left, Horizontal_Up. `top` must already carry
/// the above-right substitution (and, for 8x8, the
/// neighbour filtering of §8.3.2.2.1). Returns the block in
/// raster order; `size` is 4 or 8.
fn predict_directional(
    mode: u8,
    size: usize,
    top: &[u8; 16],
    left: &[u8; 16],
    corner: u8,
    top_available: bool,
    left_available: bool,
) -> Vec<u8> {
    // Extended neighbour sequences: t[-1] is the corner,
    // t[0..] the top row; l[-1] is the corner, l[0..] the
    // left column. Index helpers keep the spec equations
    // readable.
    let t = |i: i32| -> i32 {
        if i < 0 {
            corner as i32
        } else {
            top[i as usize] as i32
        }
    };
    let l = |i: i32| -> i32 {
        if i < 0 {
            corner as i32
        } else {
            left[i as usize] as i32
        }
    };
    let n = size as i32;
    let mut out = vec![0u8; size * size];
    for y in 0..n {
        for x in 0..n {
            let v = match mode {
                0 => t(x),
                1 => l(y),
                2 => {
                    let top_sum: i32 = (0..n).map(|i| t(i)).sum();
                    let left_sum: i32 = (0..n).map(|i| l(i)).sum();
                    let shift = if size == 4 { 2 } else { 3 };
                    match (top_available, left_available) {
                        (true, true) => (top_sum + left_sum + (1 << shift)) >> (shift + 1),
                        (true, false) => (top_sum + (1 << (shift - 1))) >> shift,
                        (false, true) => (left_sum + (1 << (shift - 1))) >> shift,
                        (false, false) => 128,
                    }
                }
                3 => {
                    if x == n - 1 && y == n - 1 {
                        (t(2 * n - 2) + 3 * t(2 * n - 1) + 2) >> 2
                    } else {
                        (t(x + y) + 2 * t(x + y + 1) + t(x + y + 2) + 2) >> 2
                    }
                }
                4 => {
                    // Constant along x-y diagonals; the
                    // source triplet straddles the corner.
                    let z = x - y;
                    if z == 0 {
                        (l(0) + 2 * t(-1) + t(0) + 2) >> 2
                    } else if z > 0 {
                        (t(z - 2) + 2 * t(z - 1) + t(z) + 2) >> 2
                    } else {
                        (l(-z - 2) + 2 * l(-z - 1) + l(-z) + 2) >> 2
                    }
                }
                5 => {
                    let z = 2 * x - y;
                    if z == 0
                        || z == 2
                        || z == 4
                        || z == 6
                        || z == 8
                        || z == 10
                        || z == 12
                        || z == 14
                    {
                        (t(x - (y >> 1) - 1) + t(x - (y >> 1)) + 1) >> 1
                    } else if z > 0 {
                        (t(x - (y >> 1) - 2) + 2 * t(x - (y >> 1) - 1) + t(x - (y >> 1)) + 2) >> 2
                    } else if z == -1 {
                        (l(0) + 2 * t(-1) + t(0) + 2) >> 2
                    } else {
                        (l(y - 2 * x - 1) + 2 * l(y - 2 * x - 2) + l(y - 2 * x - 3) + 2) >> 2
                    }
                }
                6 => {
                    let z = 2 * y - x;
                    if z == 0
                        || z == 2
                        || z == 4
                        || z == 6
                        || z == 8
                        || z == 10
                        || z == 12
                        || z == 14
                    {
                        (l(y - (x >> 1) - 1) + l(y - (x >> 1)) + 1) >> 1
                    } else if z > 0 {
                        (l(y - (x >> 1) - 2) + 2 * l(y - (x >> 1) - 1) + l(y - (x >> 1)) + 2) >> 2
                    } else if z == -1 {
                        (t(0) + 2 * t(-1) + l(0) + 2) >> 2
                    } else {
                        (t(x - 2 * y - 1) + 2 * t(x - 2 * y - 2) + t(x - 2 * y - 3) + 2) >> 2
                    }
                }
                7 => {
                    let z = x + (y >> 1);
                    if y % 2 == 0 {
                        (t(z) + t(z + 1) + 1) >> 1
                    } else {
                        (t(z) + 2 * t(z + 1) + t(z + 2) + 2) >> 2
                    }
                }
                _ => {
                    // Horizontal_Up: the left column ends at
                    // l[size-1]; below that the last sample
                    // repeats (§8.3.1.2.9 / §8.3.2.2.9).
                    let z = y + (x >> 1);
                    if z >= n - 1 {
                        l(n - 1)
                    } else if x % 2 == 1 && z == n - 2 {
                        (l(n - 2) + 3 * l(n - 1) + 2) >> 2
                    } else if x % 2 == 0 {
                        (l(z) + l(z + 1) + 1) >> 1
                    } else {
                        (l(z) + 2 * l(z + 1) + l(z + 2) + 2) >> 2
                    }
                }
            };
            out[(y * n + x) as usize] = clip1(v);
        }
    }
    out
}

/// Intra_4x4 prediction (§8.3.1.2), raster order.
pub fn predict_intra_4x4(mode: u8, nb: &IntraNeighbours) -> [u8; 16] {
    let top = nb.top_substituted(4);
    let v = predict_directional(
        mode.min(8),
        4,
        &top,
        &nb.left,
        nb.corner,
        nb.top_available,
        nb.left_available,
    );
    v.try_into().expect("4x4 block")
}

/// Neighbour filtering for Intra_8x8 (§8.3.2.2.1): the
/// [1 2 1]/4 filter over corner/top/left, with the
/// endpoint rules p'[15,-1] = (3*p[15,-1] + p[14,-1] +
/// 2) >> 2 and p'[-1,7] = (3*p[-1,7] + p[-1,6] + 2) >> 2.
fn filter_8x8_neighbours(nb: &IntraNeighbours) -> ([u8; 16], [u8; 16], u8) {
    let top = nb.top_substituted(8);
    let mut ft = [0u8; 16];
    let mut fl = [0u8; 16];
    // Corner filtering variants (§8.3.2.2.1) for a
    // missing corner/top/left sample.
    let corner = if !nb.corner_available {
        nb.corner
    } else if nb.top_available && nb.left_available {
        ((nb.left[0] as i32 + 2 * nb.corner as i32 + top[0] as i32 + 2) >> 2) as u8
    } else if nb.top_available {
        ((3 * nb.corner as i32 + top[0] as i32 + 2) >> 2) as u8
    } else if nb.left_available {
        ((3 * nb.corner as i32 + nb.left[0] as i32 + 2) >> 2) as u8
    } else {
        nb.corner
    };
    ft[0] = if nb.corner_available {
        ((nb.corner as i32 + 2 * top[0] as i32 + top[1] as i32 + 2) >> 2) as u8
    } else {
        ((3 * top[0] as i32 + top[1] as i32 + 2) >> 2) as u8
    };
    for i in 1..15 {
        ft[i] = ((top[i - 1] as i32 + 2 * top[i] as i32 + top[i + 1] as i32 + 2) >> 2) as u8;
    }
    ft[15] = ((3 * top[15] as i32 + top[14] as i32 + 2) >> 2) as u8;
    fl[0] = if nb.corner_available {
        ((nb.corner as i32 + 2 * nb.left[0] as i32 + nb.left[1] as i32 + 2) >> 2) as u8
    } else {
        ((3 * nb.left[0] as i32 + nb.left[1] as i32 + 2) >> 2) as u8
    };
    for i in 1..7 {
        fl[i] = ((nb.left[i - 1] as i32 + 2 * nb.left[i] as i32 + nb.left[i + 1] as i32 + 2) >> 2)
            as u8;
    }
    fl[7] = ((3 * nb.left[7] as i32 + nb.left[6] as i32 + 2) >> 2) as u8;
    (ft, fl, corner)
}

/// Intra_8x8 prediction (§8.3.2.2), raster order. The
/// neighbour filtering is applied here; when the top or
/// left samples are unavailable the caller-supplied values
/// are filtered as given and only the DC mode consults the
/// availability flags (a conforming encoder does not
/// signal directional modes that need unavailable
/// samples, except above-right, which is substituted).
pub fn predict_intra_8x8(mode: u8, nb: &IntraNeighbours) -> [u8; 64] {
    let (top, left, corner) = filter_8x8_neighbours(nb);
    let v = predict_directional(
        mode.min(8),
        8,
        &top,
        &left,
        corner,
        nb.top_available,
        nb.left_available,
    );
    v.try_into().expect("8x8 block")
}

/// Intra_16x16 prediction (§8.3.3): mode 0 Vertical,
/// 1 Horizontal, 2 DC, 3 Plane. Raster order.
pub fn predict_intra_16x16(mode: u8, nb: &IntraNeighbours) -> [u8; 256] {
    let mut out = [0u8; 256];
    match mode {
        0 => {
            for y in 0..16 {
                out[y * 16..y * 16 + 16].copy_from_slice(&nb.top);
            }
        }
        1 => {
            for y in 0..16 {
                out[y * 16..y * 16 + 16].fill(nb.left[y]);
            }
        }
        3 => {
            let h: i32 = (0..8)
                .map(|x| {
                    (x as i32 + 1)
                        * (nb.top[8 + x] as i32
                            - if x < 7 {
                                nb.top[6 - x] as i32
                            } else {
                                nb.corner as i32
                            })
                })
                .sum();
            let v: i32 = (0..8)
                .map(|y| {
                    (y as i32 + 1)
                        * (nb.left[8 + y] as i32
                            - if y < 7 {
                                nb.left[6 - y] as i32
                            } else {
                                nb.corner as i32
                            })
                })
                .sum();
            let a = 16 * (nb.left[15] as i32 + nb.top[15] as i32);
            let b = (5 * h + 32) >> 6;
            let c = (5 * v + 32) >> 6;
            for y in 0..16i32 {
                for x in 0..16i32 {
                    out[(y * 16 + x) as usize] = clip1((a + b * (x - 7) + c * (y - 7) + 16) >> 5);
                }
            }
        }
        _ => {
            let top_sum: i32 = nb.top.iter().map(|&s| s as i32).sum();
            let left_sum: i32 = nb.left.iter().map(|&s| s as i32).sum();
            let dc = match (nb.top_available, nb.left_available) {
                (true, true) => (top_sum + left_sum + 16) >> 5,
                (true, false) => (top_sum + 8) >> 4,
                (false, true) => (left_sum + 8) >> 4,
                (false, false) => 128,
            };
            out.fill(dc as u8);
        }
    }
    out
}

/// Intra chroma prediction for 4:2:0 (§8.3.4): mode 0 DC
/// (with the per-quadrant availability rules), 1
/// Horizontal, 2 Vertical, 3 Plane. 8x8, raster order.
/// Only the first 8 entries of `top`/`left` are used.
pub fn predict_intra_chroma(mode: u8, nb: &IntraNeighbours) -> [u8; 64] {
    let mut out = [0u8; 64];
    match mode {
        1 => {
            for y in 0..8 {
                out[y * 8..y * 8 + 8].fill(nb.left[y]);
            }
        }
        2 => {
            for y in 0..8 {
                out[y * 8..y * 8 + 8].copy_from_slice(&nb.top[..8]);
            }
        }
        3 => {
            let h: i32 = (0..4)
                .map(|x| {
                    (x as i32 + 1)
                        * (nb.top[4 + x] as i32
                            - if x < 3 {
                                nb.top[2 - x] as i32
                            } else {
                                nb.corner as i32
                            })
                })
                .sum();
            let v: i32 = (0..4)
                .map(|y| {
                    (y as i32 + 1)
                        * (nb.left[4 + y] as i32
                            - if y < 3 {
                                nb.left[2 - y] as i32
                            } else {
                                nb.corner as i32
                            })
                })
                .sum();
            let a = 16 * (nb.left[7] as i32 + nb.top[7] as i32);
            let b = (17 * h + 16) >> 5;
            let c = (17 * v + 16) >> 5;
            for y in 0..8i32 {
                for x in 0..8i32 {
                    out[(y * 8 + x) as usize] = clip1((a + b * (x - 3) + c * (y - 3) + 16) >> 5);
                }
            }
        }
        _ => {
            let s0: i32 = nb.top[..4].iter().map(|&s| s as i32).sum();
            let s1: i32 = nb.top[4..8].iter().map(|&s| s as i32).sum();
            let t0: i32 = nb.left[..4].iter().map(|&s| s as i32).sum();
            let t1: i32 = nb.left[4..8].iter().map(|&s| s as i32).sum();
            let (top, left) = (nb.top_available, nb.left_available);
            // Quadrant DC values (§8.3.4.1): the upper-right
            // quadrant falls back to the upper-left left
            // samples and the lower-left to the upper-left
            // top samples when its own edge is unavailable.
            let dc = [
                match (top, left) {
                    (true, true) => (s0 + t0 + 4) >> 3,
                    (true, false) => (s0 + 2) >> 2,
                    (false, true) => (t0 + 2) >> 2,
                    (false, false) => 128,
                },
                if top {
                    (s1 + 2) >> 2
                } else if left {
                    (t0 + 2) >> 2
                } else {
                    128
                },
                if left {
                    (t1 + 2) >> 2
                } else if top {
                    (s0 + 2) >> 2
                } else {
                    128
                },
                match (top, left) {
                    (true, true) => (s1 + t1 + 4) >> 3,
                    (true, false) => (s1 + 2) >> 2,
                    (false, true) => (t1 + 2) >> 2,
                    (false, false) => 128,
                },
            ];
            for y in 0..8 {
                for x in 0..8 {
                    let q = (y / 4) * 2 + (x / 4);
                    out[y * 8 + x] = dc[q] as u8;
                }
            }
        }
    }
    out
}

// ---- Scaling and inverse transform (§8.5.10–§8.5.13) ----

use crate::decoder::{DecodeError, DecodeResult};
use crate::h264::{
    CabacSlice, CavlcBlock, CavlcSlice, IntraMbKind, MacroblockKind, Pps, SliceType, Sps,
};

/// normAdjust for 4x4 blocks (§8.5.9): rows are qP % 6,
/// columns are the (even,even) / (odd,odd) / mixed
/// position categories. LevelScale is weightScale *
/// normAdjust; the default (flat) scaling list has
/// weightScale 16 everywhere. Custom lists are refused
/// at picture level.
const NORM_ADJUST_4X4: [[i32; 3]; 6] = [
    [10, 16, 13],
    [11, 18, 14],
    [13, 20, 16],
    [14, 23, 18],
    [16, 25, 20],
    [18, 29, 23],
];

/// normAdjust8x8 (§8.5.9): rows are qP % 6, columns the
/// six position categories of §8.5.9.
const NORM_ADJUST_8X8: [[i32; 6]; 6] = [
    [20, 18, 32, 19, 25, 24],
    [22, 19, 35, 21, 28, 26],
    [26, 23, 42, 24, 33, 31],
    [28, 25, 45, 26, 35, 33],
    [32, 28, 51, 30, 40, 38],
    [36, 32, 58, 34, 46, 43],
];

fn level_scale_4x4(qp_mod6: usize, i: usize, j: usize) -> i32 {
    let cat = match (i % 2, j % 2) {
        (0, 0) => 0,
        (1, 1) => 1,
        _ => 2,
    };
    16 * NORM_ADJUST_4X4[qp_mod6][cat]
}

fn level_scale_8x8(qp_mod6: usize, i: usize, j: usize) -> i32 {
    let cat = if i % 4 == 0 && j % 4 == 0 {
        0
    } else if i % 2 == 1 && j % 2 == 1 {
        1
    } else if i % 4 == 2 && j % 4 == 2 {
        2
    } else if (i % 4 == 0 && j % 2 == 1) || (i % 2 == 1 && j % 4 == 0) {
        3
    } else if (i % 4 == 0 && j % 4 == 2) || (i % 4 == 2 && j % 4 == 0) {
        4
    } else {
        5
    };
    16 * NORM_ADJUST_8X8[qp_mod6][cat]
}

/// Chroma QP derivation (§8.5.8, Table 8-15) for 8-bit
/// 4:2:0: qP_C as a function of qP_I = qP_Y + offset,
/// clipped to 0..=51.
pub fn chroma_qp(qp_y: i32, offset: i32) -> i32 {
    const TABLE: [i32; 52] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
        25, 26, 27, 28, 29, 29, 30, 31, 32, 32, 33, 34, 34, 35, 35, 36, 36, 37, 37, 37, 38, 38, 38,
        39, 39, 39, 39,
    ];
    TABLE[qp_y.saturating_add(offset).clamp(0, 51) as usize]
}

/// Zigzag scan positions (raster index per scan index)
/// for 4x4 blocks (§8.5.6, frame scan).
const ZIGZAG_4X4: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];

/// Zigzag scan positions for 8x8 blocks (§8.5.7, frame
/// scan), generated by anti-diagonals.
fn zigzag_8x8() -> [usize; 64] {
    let mut out = [0usize; 64];
    let mut k = 0;
    for s in 0..15i32 {
        // Anti-diagonal x + y = s, traversed in the
        // direction the frame scan specifies.
        let lo = (s - 7).max(0);
        let hi = s.min(7);
        if s % 2 == 0 {
            for x in lo..=hi {
                out[k] = ((s - x) * 8 + x) as usize;
                k += 1;
            }
        } else {
            for x in (lo..=hi).rev() {
                out[k] = ((s - x) * 8 + x) as usize;
                k += 1;
            }
        }
    }
    out
}

fn unscan_4x4(scan: &[i32]) -> [i32; 16] {
    let mut out = [0i32; 16];
    for (k, &v) in scan.iter().take(16).enumerate() {
        out[ZIGZAG_4X4[k]] = v;
    }
    out
}

/// One-dimensional 4-point inverse transform (§8.5.12.2).
fn idct4(v: [i64; 4]) -> [i64; 4] {
    let e0 = v[0] + v[2];
    let e1 = v[0] - v[2];
    let e2 = (v[1] >> 1) - v[3];
    let e3 = v[1] + (v[3] >> 1);
    [e0 + e3, e1 + e2, e1 - e2, e0 - e3]
}

/// Residual samples for one 4x4 block (§8.5.12): scaling
/// then the integer inverse transform, raster order in
/// and out. `dc_prescaled` is set for Intra_16x16 luma
/// and chroma blocks, whose DC coefficient arrives
/// already scaled by the DC process (§8.5.10/§8.5.11) and
/// passes through scaling unchanged (Eq. 8-335).
pub fn residual_4x4(coeffs: [i32; 16], qp: i32, dc_prescaled: bool) -> [i32; 16] {
    // i64 throughout: hostile CABAC levels (up to 2^20)
    // at high QP overflow i32 scaling shifts.
    let qp = qp.clamp(0, 51);
    let mut d = [0i64; 16];
    for i in 0..4 {
        for j in 0..4 {
            let c = coeffs[i * 4 + j] as i64;
            let ls = level_scale_4x4((qp % 6) as usize, i, j) as i64;
            d[i * 4 + j] = if dc_prescaled && i == 0 && j == 0 {
                c
            } else if qp >= 24 {
                (c * ls) << (qp / 6 - 4)
            } else {
                (c * ls + (1 << (3 - qp / 6))) >> (4 - qp / 6)
            };
        }
    }
    // Horizontal rows, then vertical columns.
    let mut f = [0i64; 16];
    for i in 0..4 {
        let row = idct4([d[i * 4], d[i * 4 + 1], d[i * 4 + 2], d[i * 4 + 3]]);
        f[i * 4..i * 4 + 4].copy_from_slice(&row);
    }
    let mut r = [0i32; 16];
    for j in 0..4 {
        let col = idct4([f[j], f[4 + j], f[8 + j], f[12 + j]]);
        for i in 0..4 {
            r[i * 4 + j] = ((col[i] + 32) >> 6).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        }
    }
    r
}

/// One-dimensional 8-point inverse transform (§8.5.13.2).
fn idct8(v: [i64; 8]) -> [i64; 8] {
    let e = [
        v[0] + v[4],
        -v[3] + v[5] - v[7] - (v[7] >> 1),
        v[0] - v[4],
        v[1] + v[7] - v[3] - (v[3] >> 1),
        (v[2] >> 1) - v[6],
        -v[1] + v[7] + v[5] + (v[5] >> 1),
        v[2] + (v[6] >> 1),
        v[3] + v[5] + v[1] + (v[1] >> 1),
    ];
    let f = [
        e[0] + e[6],
        e[1] + (e[7] >> 2),
        e[2] + e[4],
        e[3] + (e[5] >> 2),
        e[2] - e[4],
        (e[3] >> 2) - e[5],
        e[0] - e[6],
        e[7] - (e[1] >> 2),
    ];
    [
        f[0] + f[7],
        f[2] + f[5],
        f[4] + f[3],
        f[6] + f[1],
        f[6] - f[1],
        f[4] - f[3],
        f[2] - f[5],
        f[0] - f[7],
    ]
}

/// Residual samples for one 8x8 block (§8.5.13), raster
/// order in and out.
pub fn residual_8x8(coeffs: [i32; 64], qp: i32) -> [i32; 64] {
    let qp = qp.clamp(0, 51);
    let mut d = [0i64; 64];
    for i in 0..8 {
        for j in 0..8 {
            let c = coeffs[i * 8 + j] as i64;
            let ls = level_scale_8x8((qp % 6) as usize, i, j) as i64;
            d[i * 8 + j] = if qp >= 36 {
                (c * ls) << (qp / 6 - 6)
            } else {
                (c * ls + (1 << (5 - qp / 6))) >> (6 - qp / 6)
            };
        }
    }
    let mut g = [0i64; 64];
    for i in 0..8 {
        let mut row = [0i64; 8];
        row.copy_from_slice(&d[i * 8..i * 8 + 8]);
        g[i * 8..i * 8 + 8].copy_from_slice(&idct8(row));
    }
    let mut r = [0i32; 64];
    for j in 0..8 {
        let mut col = [0i64; 8];
        for i in 0..8 {
            col[i] = g[i * 8 + j];
        }
        let col = idct8(col);
        for i in 0..8 {
            r[i * 8 + j] = ((col[i] + 32) >> 6).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        }
    }
    r
}

/// Intra_16x16 DC scaling (§8.5.10): Hadamard transform
/// of the 4x4 DC levels (raster order) then scaling.
/// Output `dc[i * 4 + j]` is the scaled DC for the 4x4
/// block at block column j, block row i.
fn intra16_dc(dc_scan: &[i32]) -> [i64; 16] {
    let c = unscan_4x4(dc_scan);
    // f = H c H with H rows [1 1 1 1; 1 1 -1 -1;
    // 1 -1 -1 1; 1 -1 1 -1].
    const H: [[i32; 4]; 4] = [[1, 1, 1, 1], [1, 1, -1, -1], [1, -1, -1, 1], [1, -1, 1, -1]];
    let mut f = [0i64; 16];
    for i in 0..4 {
        for j in 0..4 {
            let mut acc = 0i64;
            for k in 0..4 {
                for l in 0..4 {
                    acc += H[i][k] as i64 * c[k * 4 + l] as i64 * H[l][j] as i64;
                }
            }
            f[i * 4 + j] = acc;
        }
    }
    f
}

fn scale_intra16_dc(f: [i64; 16], qp: i32) -> [i32; 16] {
    let qp = qp.clamp(0, 51);
    let ls = level_scale_4x4((qp % 6) as usize, 0, 0) as i64;
    let mut out = [0i32; 16];
    for (o, &v) in out.iter_mut().zip(f.iter()) {
        let scaled = if qp >= 36 {
            (v * ls) << (qp / 6 - 6)
        } else {
            (v * ls + (1 << (5 - qp / 6))) >> (6 - qp / 6)
        };
        *o = scaled.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    }
    out
}

/// Chroma DC scaling for 4:2:0 (§8.5.11): 2x2 Hadamard
/// then scaling. Input levels are in scan order
/// (raster for 2x2); output `dc[i * 2 + j]` is the
/// scaled DC for chroma4x4BlkIdx i * 2 + j.
fn chroma_dc(dc_scan: &[i32], qp_c: i32) -> [i32; 4] {
    let qp_c = qp_c.clamp(0, 51);
    let c = [
        dc_scan.first().copied().unwrap_or(0) as i64,
        dc_scan.get(1).copied().unwrap_or(0) as i64,
        dc_scan.get(2).copied().unwrap_or(0) as i64,
        dc_scan.get(3).copied().unwrap_or(0) as i64,
    ];
    let f = [
        c[0] + c[1] + c[2] + c[3],
        c[0] - c[1] + c[2] - c[3],
        c[0] + c[1] - c[2] - c[3],
        c[0] - c[1] - c[2] + c[3],
    ];
    let ls = level_scale_4x4((qp_c % 6) as usize, 0, 0) as i64;
    let mut out = [0i32; 4];
    for (o, &v) in out.iter_mut().zip(f.iter()) {
        *o = ((v * ls << (qp_c / 6)) >> 5).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    }
    out
}

// ---- I-picture reconstruction ----

/// Per-macroblock facts retained for the deblocking
/// stage and for reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReconMb {
    pub qp: i32,
    pub intra: bool,
    pub i_pcm: bool,
    /// Chroma QP per component (Cb, Cr), already mapped
    /// through Table 8-15 and the PPS offsets; for I_PCM
    /// this is the chroma QP corresponding to QPY = 0,
    /// as §8.7.2 requires for deblocking.
    pub chroma_qp: [i32; 2],
    pub coded_block_pattern: u32,
    pub transform_size_8x8: bool,
    pub slice_index: usize,
    /// Non-zero transform coefficient levels per 4x4 luma
    /// block (luma4x4BlkIdx order), for bS derivation.
    pub luma_nonzero_blocks: [bool; 16],
    /// Non-zero levels per 8x8 luma block (quadrant
    /// order), used when `transform_size_8x8`.
    pub luma8_nonzero_blocks: [bool; 4],
    /// Effective disable_deblocking_filter_idc of this
    /// macroblock's slice (0 when the PPS carries no
    /// deblocking control).
    pub disable_deblocking_filter_idc: u32,
    /// FilterOffsetA / FilterOffsetB of the slice
    /// (twice the signalled div2 offsets, §7.4.3).
    pub filter_offset_a: i32,
    pub filter_offset_b: i32,
}

/// A reconstructed picture, 8-bit 4:2:0 at coded size
/// (cropping not applied). The reconstruct functions
/// return it prior to deblocking (§8.5.14); call
/// [`ReconFrame::deblock`] for the decoded picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconFrame {
    pub width: usize,
    pub height: usize,
    pub luma: Vec<u8>,
    pub cb: Vec<u8>,
    pub cr: Vec<u8>,
    pub macroblocks: Vec<ReconMb>,
}

impl ReconFrame {
    /// Planar YUV 4:2:0 bytes (Y, then Cb, then Cr), the
    /// layout FFmpeg's rawvideo output uses.
    pub fn to_yuv420(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.luma.len() + self.cb.len() + self.cr.len());
        out.extend_from_slice(&self.luma);
        out.extend_from_slice(&self.cb);
        out.extend_from_slice(&self.cr);
        out
    }
}

// ---- Deblocking filter (§8.7) ----

/// Table 8-16 alpha' by indexA (8-bit samples, so the
/// bit-depth scaling of Eqs. 8-456..8-459 is 1).
const DEBLOCK_ALPHA: [i32; 52] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 4, 5, 6, 7, 8, 9, 10, 12, 13, 15, 17, 20,
    22, 25, 28, 32, 36, 40, 45, 50, 56, 63, 71, 80, 90, 101, 113, 127, 144, 162, 182, 203, 226,
    255, 255,
];
/// Table 8-16 beta' by indexB.
const DEBLOCK_BETA: [i32; 52] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 6, 6, 7, 7, 8, 8,
    9, 9, 10, 10, 11, 11, 12, 12, 13, 13, 14, 14, 15, 15, 16, 16, 17, 17, 18, 18,
];
/// Table 8-17 t'C0 by indexA, rows for bS = 1, 2, 3.
const DEBLOCK_TC0: [[i32; 52]; 3] = [
    [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, 6, 6, 7, 8, 9, 10, 11, 13,
    ],
    [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 2, 2, 2, 2, 3, 3, 3, 4, 4, 5, 5, 6, 7, 8, 8, 10, 11, 12, 13, 15, 17,
    ],
    [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2,
        2, 3, 3, 3, 4, 4, 4, 5, 6, 6, 7, 8, 9, 10, 11, 13, 14, 16, 18, 20, 23, 25,
    ],
];

fn clip3(v: i32, lo: i32, hi: i32) -> i32 {
    v.clamp(lo, hi)
}

/// Filter one set of samples across an edge (§8.7.2):
/// thresholds from §8.7.2.2, weak filtering (§8.7.2.3)
/// for bS < 4, strong filtering (§8.7.2.4) for bS == 4.
/// Returns the filtered p0..p2 and q0..q2.
fn filter_edge_samples(
    p: [i32; 4],
    q: [i32; 4],
    bs: u32,
    chroma_style: bool,
    qp_p: i32,
    qp_q: i32,
    offset_a: i32,
    offset_b: i32,
) -> ([i32; 3], [i32; 3]) {
    let unchanged = ([p[0], p[1], p[2]], [q[0], q[1], q[2]]);
    if bs == 0 {
        return unchanged;
    }
    let qp_av = (qp_p + qp_q + 1) >> 1;
    let index_a = clip3(qp_av + offset_a, 0, 51) as usize;
    let index_b = clip3(qp_av + offset_b, 0, 51) as usize;
    let alpha = DEBLOCK_ALPHA[index_a];
    let beta = DEBLOCK_BETA[index_b];
    // Eq. 8-460.
    if (p[0] - q[0]).abs() >= alpha || (p[1] - p[0]).abs() >= beta || (q[1] - q[0]).abs() >= beta {
        return unchanged;
    }
    let ap = (p[2] - p[0]).abs();
    let aq = (q[2] - q[0]).abs();
    if bs < 4 {
        let tc0 = DEBLOCK_TC0[(bs - 1) as usize][index_a];
        let tc = if chroma_style {
            tc0 + 1
        } else {
            tc0 + i32::from(ap < beta) + i32::from(aq < beta)
        };
        let delta = clip3((((q[0] - p[0]) << 2) + (p[1] - q[1]) + 4) >> 3, -tc, tc);
        let mut pf = [clip1(p[0] + delta) as i32, p[1], p[2]];
        let mut qf = [clip1(q[0] - delta) as i32, q[1], q[2]];
        if !chroma_style && ap < beta {
            pf[1] = p[1]
                + clip3(
                    (p[2] + ((p[0] + q[0] + 1) >> 1) - (p[1] << 1)) >> 1,
                    -tc0,
                    tc0,
                );
        }
        if !chroma_style && aq < beta {
            qf[1] = q[1]
                + clip3(
                    (q[2] + ((p[0] + q[0] + 1) >> 1) - (q[1] << 1)) >> 1,
                    -tc0,
                    tc0,
                );
        }
        (pf, qf)
    } else {
        let strong_p = !chroma_style && ap < beta && (p[0] - q[0]).abs() < ((alpha >> 2) + 2);
        let pf = if strong_p {
            [
                (p[2] + 2 * p[1] + 2 * p[0] + 2 * q[0] + q[1] + 4) >> 3,
                (p[2] + p[1] + p[0] + q[0] + 2) >> 2,
                (2 * p[3] + 3 * p[2] + p[1] + p[0] + q[0] + 4) >> 3,
            ]
        } else {
            [(2 * p[1] + p[0] + q[1] + 2) >> 2, p[1], p[2]]
        };
        let strong_q = !chroma_style && aq < beta && (p[0] - q[0]).abs() < ((alpha >> 2) + 2);
        let qf = if strong_q {
            [
                (p[1] + 2 * p[0] + 2 * q[0] + 2 * q[1] + q[2] + 4) >> 3,
                (p[0] + q[0] + q[1] + q[2] + 2) >> 2,
                (2 * q[3] + 3 * q[2] + q[1] + q[0] + p[0] + 4) >> 3,
            ]
        } else {
            [(2 * q[1] + q[0] + p[1] + 2) >> 2, q[1], q[2]]
        };
        (pf, qf)
    }
}

/// Boundary strength (§8.7.2.1) for a luma edge between
/// luma samples `p_xy` and `q_xy`. Motion-vector /
/// reference-picture conditions for bS == 1 are not
/// retained in [`ReconMb`]; reconstructed pictures are
/// intra-only today, so those conditions cannot arise
/// (intra edges give bS 3/4 before they are reached).
fn boundary_strength(
    mbs: &[ReconMb],
    mb_w: usize,
    p_xy: (usize, usize),
    q_xy: (usize, usize),
    vertical: bool,
) -> u32 {
    let mb_of = |(x, y): (usize, usize)| (y / 16) * mb_w + x / 16;
    let (p_mb, q_mb) = (&mbs[mb_of(p_xy)], &mbs[mb_of(q_xy)]);
    let mb_edge = if vertical {
        q_xy.0 % 16 == 0
    } else {
        q_xy.1 % 16 == 0
    };
    if mb_edge && (p_mb.intra || q_mb.intra) {
        return 4;
    }
    if p_mb.intra || q_mb.intra {
        return 3;
    }
    let nonzero = |mb: &ReconMb, (x, y): (usize, usize)| {
        if mb.transform_size_8x8 {
            mb.luma8_nonzero_blocks[((y % 16) / 8) * 2 + (x % 16) / 8]
        } else {
            mb.luma_nonzero_blocks[blk4_idx((x % 16) / 4, (y % 16) / 4)]
        }
    };
    if nonzero(p_mb, p_xy) || nonzero(q_mb, q_xy) {
        2
    } else {
        0
    }
}

/// Filter the single sample line crossing an edge at
/// q-side sample (`qx`, `qy`) in `plane`. For chroma
/// edges `comp` selects the chroma QP and bS is taken
/// from the corresponding luma edge (§8.7.2).
#[allow(clippy::too_many_arguments)]
fn deblock_sample_line(
    plane: &mut [u8],
    stride: usize,
    qx: usize,
    qy: usize,
    vertical: bool,
    chroma_comp: Option<usize>,
    mbs: &[ReconMb],
    mb_w: usize,
) {
    let coord = |i: i32, q_side: bool| -> (usize, usize) {
        let d = if q_side { i } else { -i - 1 };
        if vertical {
            ((qx as i32 + d) as usize, qy)
        } else {
            (qx, (qy as i32 + d) as usize)
        }
    };
    let mut p = [0i32; 4];
    let mut q = [0i32; 4];
    for i in 0..4 {
        let (x, y) = coord(i as i32, false);
        p[i] = plane[y * stride + x] as i32;
        let (x, y) = coord(i as i32, true);
        q[i] = plane[y * stride + x] as i32;
    }
    // Luma coordinates of p0/q0 for bS and QP derivation.
    let (p_luma, q_luma) = match chroma_comp {
        None => (coord(0, false), coord(0, true)),
        Some(_) => {
            let q_luma = (2 * qx, 2 * qy);
            let p_luma = if vertical {
                (2 * qx - 1, 2 * qy)
            } else {
                (2 * qx, 2 * qy - 1)
            };
            (p_luma, q_luma)
        }
    };
    let bs = boundary_strength(mbs, mb_w, p_luma, q_luma, vertical);
    let mb_of = |(x, y): (usize, usize)| &mbs[(y / 16) * mb_w + x / 16];
    let (p_mb, q_mb) = (mb_of(p_luma), mb_of(q_luma));
    let (qp_p, qp_q) = match chroma_comp {
        None => (
            if p_mb.i_pcm { 0 } else { p_mb.qp },
            if q_mb.i_pcm { 0 } else { q_mb.qp },
        ),
        Some(comp) => (p_mb.chroma_qp[comp], q_mb.chroma_qp[comp]),
    };
    let (pf, qf) = filter_edge_samples(
        p,
        q,
        bs,
        chroma_comp.is_some(),
        qp_p,
        qp_q,
        q_mb.filter_offset_a,
        q_mb.filter_offset_b,
    );
    for i in 0..3 {
        let (x, y) = coord(i as i32, false);
        plane[y * stride + x] = clip1(pf[i]);
        let (x, y) = coord(i as i32, true);
        plane[y * stride + x] = clip1(qf[i]);
    }
}

impl ReconFrame {
    /// Apply the deblocking filter (§8.7) in place,
    /// turning the pre-deblocking reconstruction into
    /// the decoded picture. Macroblocks are processed in
    /// raster order; per macroblock, vertical luma edges
    /// then horizontal luma edges, then Cb and Cr edges
    /// (vertical then horizontal). Slice
    /// disable_deblocking_filter_idc is honoured: 1
    /// disables filtering for the slice's macroblocks, 2
    /// additionally skips edges on slice boundaries.
    /// Calling this twice would filter twice; it is not
    /// idempotent.
    pub fn deblock(&mut self) {
        // Public fields: refuse to index inconsistent
        // geometry rather than panic.
        if self.width > 16384
            || self.height > 16384
            || self.width % 16 != 0
            || self.height % 16 != 0
            || self.luma.len() < self.width * self.height
            || self.cb.len() < self.width * self.height / 4
            || self.cr.len() < self.width * self.height / 4
            || self.macroblocks.len() < (self.width / 16) * (self.height / 16)
        {
            return;
        }
        let mb_w = self.width / 16;
        let mb_h = self.height / 16;
        let mbs = self.macroblocks.clone();
        for addr in 0..mb_w * mb_h {
            let info = mbs[addr];
            if info.disable_deblocking_filter_idc == 1 {
                continue;
            }
            let (mb_x, mb_y) = (addr % mb_w, addr / mb_w);
            let slice_boundary = |other: usize| {
                info.disable_deblocking_filter_idc == 2
                    && mbs[other].slice_index != info.slice_index
            };
            let filter_left = mb_x > 0 && !slice_boundary(addr - 1);
            let filter_top = mb_y > 0 && !slice_boundary(addr - mb_w);
            // Luma vertical edges, left to right. With the
            // 8x8 transform only the macroblock edge and
            // the central edge are filtered (§8.7).
            let mut v_edges: Vec<usize> = Vec::new();
            if filter_left {
                v_edges.push(0);
            }
            if info.transform_size_8x8 {
                v_edges.push(8);
            } else {
                v_edges.extend([4, 8, 12]);
            }
            for ex in v_edges {
                for y in mb_y * 16..mb_y * 16 + 16 {
                    deblock_sample_line(
                        &mut self.luma,
                        self.width,
                        mb_x * 16 + ex,
                        y,
                        true,
                        None,
                        &mbs,
                        mb_w,
                    );
                }
            }
            let mut h_edges: Vec<usize> = Vec::new();
            if filter_top {
                h_edges.push(0);
            }
            if info.transform_size_8x8 {
                h_edges.push(8);
            } else {
                h_edges.extend([4, 8, 12]);
            }
            for ey in h_edges {
                for x in mb_x * 16..mb_x * 16 + 16 {
                    deblock_sample_line(
                        &mut self.luma,
                        self.width,
                        x,
                        mb_y * 16 + ey,
                        false,
                        None,
                        &mbs,
                        mb_w,
                    );
                }
            }
            // Chroma (4:2:0): macroblock edge plus the
            // central internal edge, per component.
            for comp in 0..2 {
                let cw = self.width / 2;
                let mut cv_edges: Vec<usize> = Vec::new();
                if filter_left {
                    cv_edges.push(0);
                }
                cv_edges.push(4);
                for ex in cv_edges {
                    for y in mb_y * 8..mb_y * 8 + 8 {
                        let plane = if comp == 0 {
                            &mut self.cb
                        } else {
                            &mut self.cr
                        };
                        deblock_sample_line(
                            plane,
                            cw,
                            mb_x * 8 + ex,
                            y,
                            true,
                            Some(comp),
                            &mbs,
                            mb_w,
                        );
                    }
                }
                let mut ch_edges: Vec<usize> = Vec::new();
                if filter_top {
                    ch_edges.push(0);
                }
                ch_edges.push(4);
                for ey in ch_edges {
                    for x in mb_x * 8..mb_x * 8 + 8 {
                        let plane = if comp == 0 {
                            &mut self.cb
                        } else {
                            &mut self.cr
                        };
                        deblock_sample_line(
                            plane,
                            cw,
                            x,
                            mb_y * 8 + ey,
                            false,
                            Some(comp),
                            &mbs,
                            mb_w,
                        );
                    }
                }
            }
        }
    }
}

/// Common view over the CAVLC and CABAC macroblock
/// records, which carry the same residual fields.
struct MbView<'a> {
    addr: u32,
    kind: MacroblockKind,
    intra4x4_modes: [Option<u8>; 16],
    transform_size_8x8: bool,
    intra8x8_modes: [Option<u8>; 4],
    intra_chroma_pred_mode: Option<u32>,
    coded_block_pattern: u32,
    qp: i32,
    intra16_dc: Option<&'a CavlcBlock>,
    luma_blocks: &'a [Option<CavlcBlock>],
    luma8x8_blocks: &'a [Option<CavlcBlock>],
    chroma_dc: [Option<&'a CavlcBlock>; 2],
    chroma_ac: [&'a [Option<CavlcBlock>; 4]; 2],
    pcm_samples: &'a [u16],
}

/// luma4x4BlkIdx for block column/row (bx, by) in 0..4.
fn blk4_idx(bx: usize, by: usize) -> usize {
    (by / 2) * 8 + (bx / 2) * 4 + (by % 2) * 2 + (bx % 2)
}

/// Block column/row for luma4x4BlkIdx.
fn blk4_xy(idx: usize) -> (usize, usize) {
    let bx = (idx / 4) % 2 * 2 + idx % 2;
    let by = (idx / 8) * 2 + (idx / 2) % 2;
    (bx, by)
}

#[derive(Clone, Copy)]
struct SliceDeblock {
    idc: u32,
    offset_a: i32,
    offset_b: i32,
}

struct Builder {
    mb_w: usize,
    mb_h: usize,
    width: usize,
    height: usize,
    luma: Vec<u8>,
    cb: Vec<u8>,
    cr: Vec<u8>,
    slice_of_mb: Vec<Option<usize>>,
    mbs: Vec<Option<ReconMb>>,
}

impl Builder {
    /// Whether a luma sample is available for intra
    /// prediction of the current block: inside the
    /// picture, in an earlier macroblock of the same
    /// slice, or in an earlier 4x4 block of the current
    /// macroblock (`cur_blk4` is the current block's
    /// luma4x4BlkIdx, or the first 4x4 index of the
    /// current 8x8 quadrant; `None` for 16x16).
    fn luma_available(
        &self,
        px: i32,
        py: i32,
        cur_mb: usize,
        cur_blk4: Option<usize>,
        slice_index: usize,
    ) -> bool {
        if px < 0 || py < 0 || px >= self.width as i32 || py >= self.height as i32 {
            return false;
        }
        let mb = (py as usize / 16) * self.mb_w + (px as usize / 16);
        if mb < cur_mb {
            self.slice_of_mb[mb] == Some(slice_index)
        } else if mb > cur_mb {
            false
        } else {
            match cur_blk4 {
                Some(cur) => blk4_idx((px as usize % 16) / 4, (py as usize % 16) / 4) < cur,
                None => false,
            }
        }
    }

    fn luma_neighbours(
        &self,
        x: usize,
        y: usize,
        size: usize,
        cur_mb: usize,
        cur_blk4: Option<usize>,
        slice_index: usize,
    ) -> IntraNeighbours {
        let (x, y) = (x as i32, y as i32);
        let mut nb = IntraNeighbours::none();
        for i in 0..16 {
            let (px, py) = (x + i as i32, y - 1);
            if px >= 0 && py >= 0 && (px as usize) < self.width && (py as usize) < self.height {
                nb.top[i] = self.luma[py as usize * self.width + px as usize];
            }
            let (px, py) = (x - 1, y + i as i32);
            if px >= 0 && py >= 0 && (px as usize) < self.width && (py as usize) < self.height {
                nb.left[i] = self.luma[py as usize * self.width + px as usize];
            }
        }
        if x > 0 && y > 0 {
            nb.corner = self.luma[(y as usize - 1) * self.width + (x as usize - 1)];
        }
        let avail = |px: i32, py: i32| self.luma_available(px, py, cur_mb, cur_blk4, slice_index);
        nb.top_available = (0..size as i32).all(|i| avail(x + i, y - 1));
        nb.left_available = (0..size as i32).all(|i| avail(x - 1, y + i));
        nb.corner_available = avail(x - 1, y - 1);
        nb.top_right_available = (size as i32..2 * size as i32).all(|i| avail(x + i, y - 1));
        nb
    }

    fn chroma_neighbours(
        &self,
        plane: &[u8],
        mb_x: usize,
        mb_y: usize,
        cur_mb: usize,
        slice_index: usize,
    ) -> IntraNeighbours {
        let cw = self.width / 2;
        let (cx, cy) = (mb_x * 8, mb_y * 8);
        let mut nb = IntraNeighbours::none();
        for i in 0..8 {
            if cy > 0 && cx + i < cw {
                nb.top[i] = plane[(cy - 1) * cw + cx + i];
            }
            if cx > 0 && cy + i < self.height / 2 {
                nb.left[i] = plane[(cy + i) * cw + cx - 1];
            }
        }
        if cx > 0 && cy > 0 {
            nb.corner = plane[(cy - 1) * cw + cx - 1];
        }
        let mb_avail = |mb: usize| self.slice_of_mb.get(mb) == Some(&Some(slice_index));
        nb.top_available = mb_y > 0 && mb_avail(cur_mb - self.mb_w);
        nb.left_available = mb_x > 0 && mb_avail(cur_mb - 1);
        nb.corner_available = mb_x > 0 && mb_y > 0 && mb_avail(cur_mb - self.mb_w - 1);
        nb.top_right_available = false;
        nb
    }

    fn add_block(
        plane: &mut [u8],
        stride: usize,
        x: usize,
        y: usize,
        size: usize,
        pred: &[u8],
        residual: &[i32],
    ) {
        for row in 0..size {
            for col in 0..size {
                let v = pred[row * size + col] as i32 + residual[row * size + col];
                plane[(y + row) * stride + x + col] = clip1(v);
            }
        }
    }

    fn reconstruct_mb(
        &mut self,
        mb: &MbView,
        pps: &Pps,
        slice_index: usize,
        deblock: SliceDeblock,
    ) -> DecodeResult<()> {
        let addr = mb.addr as usize;
        if addr >= self.mb_w * self.mb_h {
            return Err(DecodeError::Invalid(format!(
                "macroblock address {addr} outside picture"
            )));
        }
        if self.mbs[addr].is_some() {
            return Err(DecodeError::Invalid(format!(
                "macroblock {addr} decoded twice"
            )));
        }
        let kind = match mb.kind {
            MacroblockKind::Intra(k) => k,
            MacroblockKind::Inter(_) | MacroblockKind::Skipped => {
                return Err(DecodeError::Unsupported(
                    "H.264 inter macroblock reconstruction (motion compensation) not implemented"
                        .into(),
                ))
            }
        };
        if !(0..=51).contains(&mb.qp) {
            return Err(DecodeError::Invalid(format!(
                "macroblock QP {} out of range",
                mb.qp
            )));
        }
        let (mb_x, mb_y) = (addr % self.mb_w, addr / self.mb_w);
        let (x0, y0) = (mb_x * 16, mb_y * 16);
        // Mark the slice before neighbour derivation so
        // same-macroblock blocks see each other; earlier
        // macroblocks carry their own slice index.
        self.slice_of_mb[addr] = Some(slice_index);
        let i_pcm = matches!(kind, IntraMbKind::Pcm);
        let chroma_qp_arr = [0usize, 1].map(|comp| {
            let offset = if comp == 0 {
                pps.chroma_qp_index_offset
            } else {
                pps.second_chroma_qp_index_offset
                    .unwrap_or(pps.chroma_qp_index_offset)
            };
            chroma_qp(if i_pcm { 0 } else { mb.qp }, offset)
        });
        let block_nonzero =
            |b: &Option<CavlcBlock>| b.as_ref().is_some_and(|b| b.coeffs.iter().any(|&c| c != 0));
        let mut luma8_nonzero_blocks = [false; 4];
        for q in 0..4 {
            if let Some(b) = mb.luma8x8_blocks.get(q) {
                luma8_nonzero_blocks[q] = block_nonzero(b);
            }
        }
        let mut luma_nonzero_blocks = [false; 16];
        if mb.transform_size_8x8 {
            for idx in 0..16 {
                let (bx, by) = blk4_xy(idx);
                luma_nonzero_blocks[idx] = luma8_nonzero_blocks[(by / 2) * 2 + bx / 2];
            }
        } else {
            for idx in 0..16 {
                if let Some(b) = mb.luma_blocks.get(idx) {
                    luma_nonzero_blocks[idx] = block_nonzero(b);
                }
            }
            if matches!(kind, IntraMbKind::SixteenBySixteen(_)) {
                let dc = scale_intra16_dc(
                    intra16_dc(mb.intra16_dc.map(|b| b.coeffs.as_slice()).unwrap_or(&[])),
                    mb.qp,
                );
                for idx in 0..16 {
                    let (bx, by) = blk4_xy(idx);
                    luma_nonzero_blocks[idx] |= dc[by * 4 + bx] != 0;
                }
            }
        }

        match kind {
            IntraMbKind::Pcm => {
                if mb.pcm_samples.len() < 256 + 64 + 64 {
                    return Err(DecodeError::Invalid(
                        "I_PCM macroblock short of samples".into(),
                    ));
                }
                for row in 0..16 {
                    for col in 0..16 {
                        self.luma[(y0 + row) * self.width + x0 + col] =
                            clip1(mb.pcm_samples[row * 16 + col] as i32);
                    }
                }
                let cw = self.width / 2;
                for comp in 0..2 {
                    let plane = if comp == 0 {
                        &mut self.cb
                    } else {
                        &mut self.cr
                    };
                    for row in 0..8 {
                        for col in 0..8 {
                            plane[(mb_y * 8 + row) * cw + mb_x * 8 + col] =
                                clip1(mb.pcm_samples[256 + comp * 64 + row * 8 + col] as i32);
                        }
                    }
                }
            }
            IntraMbKind::SixteenBySixteen(mode) => {
                let nb = self.luma_neighbours(x0, y0, 16, addr, None, slice_index);
                let pred = predict_intra_16x16(mode, &nb);
                let dc = scale_intra16_dc(
                    intra16_dc(mb.intra16_dc.map(|b| b.coeffs.as_slice()).unwrap_or(&[])),
                    mb.qp,
                );
                for idx in 0..16 {
                    let (bx, by) = blk4_xy(idx);
                    let mut coeffs = [0i32; 16];
                    coeffs[0] = dc[by * 4 + bx];
                    if let Some(Some(block)) = mb.luma_blocks.get(idx) {
                        // AC levels in scan order from
                        // position 1.
                        let mut scan = [0i32; 16];
                        for (k, &v) in block.coeffs.iter().take(15).enumerate() {
                            scan[k + 1] = v;
                        }
                        let raster = unscan_4x4(&scan);
                        coeffs[1..].copy_from_slice(&raster[1..]);
                    }
                    let residual = residual_4x4(coeffs, mb.qp, true);
                    let mut pred_block = [0u8; 16];
                    for row in 0..4 {
                        pred_block[row * 4..row * 4 + 4]
                            .copy_from_slice(&pred[(by * 4 + row) * 16 + bx * 4..][..4]);
                    }
                    Self::add_block(
                        &mut self.luma,
                        self.width,
                        x0 + bx * 4,
                        y0 + by * 4,
                        4,
                        &pred_block,
                        &residual,
                    );
                }
                self.reconstruct_chroma(mb, pps, addr, mb_x, mb_y, slice_index)?;
            }
            IntraMbKind::NxN if mb.transform_size_8x8 => {
                let zigzag = zigzag_8x8();
                for q in 0..4 {
                    let (qx, qy) = ((q % 2) * 8, (q / 2) * 8);
                    let mode = mb.intra8x8_modes[q].ok_or_else(|| {
                        DecodeError::Invalid("Intra_8x8 macroblock missing a mode".into())
                    })?;
                    let nb =
                        self.luma_neighbours(x0 + qx, y0 + qy, 8, addr, Some(q * 4), slice_index);
                    let pred = predict_intra_8x8(mode, &nb);
                    let mut coeffs = [0i32; 64];
                    if let Some(Some(block)) = mb.luma8x8_blocks.get(q) {
                        for (k, &v) in block.coeffs.iter().take(64).enumerate() {
                            coeffs[zigzag[k]] = v;
                        }
                    }
                    let residual = residual_8x8(coeffs, mb.qp);
                    Self::add_block(
                        &mut self.luma,
                        self.width,
                        x0 + qx,
                        y0 + qy,
                        8,
                        &pred,
                        &residual,
                    );
                }
                self.reconstruct_chroma(mb, pps, addr, mb_x, mb_y, slice_index)?;
            }
            IntraMbKind::NxN => {
                for idx in 0..16 {
                    let (bx, by) = blk4_xy(idx);
                    let mode = mb.intra4x4_modes[idx].ok_or_else(|| {
                        DecodeError::Invalid("Intra_4x4 macroblock missing a mode".into())
                    })?;
                    let nb = self.luma_neighbours(
                        x0 + bx * 4,
                        y0 + by * 4,
                        4,
                        addr,
                        Some(idx),
                        slice_index,
                    );
                    let pred = predict_intra_4x4(mode, &nb);
                    let mut coeffs = [0i32; 16];
                    if let Some(Some(block)) = mb.luma_blocks.get(idx) {
                        coeffs = unscan_4x4(&block.coeffs);
                    }
                    let residual = residual_4x4(coeffs, mb.qp, false);
                    Self::add_block(
                        &mut self.luma,
                        self.width,
                        x0 + bx * 4,
                        y0 + by * 4,
                        4,
                        &pred,
                        &residual,
                    );
                }
                self.reconstruct_chroma(mb, pps, addr, mb_x, mb_y, slice_index)?;
            }
        }
        self.mbs[addr] = Some(ReconMb {
            qp: mb.qp,
            intra: true,
            i_pcm,
            chroma_qp: chroma_qp_arr,
            coded_block_pattern: mb.coded_block_pattern,
            transform_size_8x8: mb.transform_size_8x8,
            slice_index,
            luma_nonzero_blocks,
            luma8_nonzero_blocks,
            disable_deblocking_filter_idc: deblock.idc,
            filter_offset_a: deblock.offset_a,
            filter_offset_b: deblock.offset_b,
        });
        Ok(())
    }

    fn reconstruct_chroma(
        &mut self,
        mb: &MbView,
        pps: &Pps,
        addr: usize,
        mb_x: usize,
        mb_y: usize,
        slice_index: usize,
    ) -> DecodeResult<()> {
        let mode = mb.intra_chroma_pred_mode.ok_or_else(|| {
            DecodeError::Invalid("intra macroblock missing chroma prediction mode".into())
        })?;
        if mode > 3 {
            return Err(DecodeError::Invalid(format!(
                "intra chroma prediction mode {mode} out of range"
            )));
        }
        let mode = mode as u8;
        let cw = self.width / 2;
        for comp in 0..2 {
            let offset = if comp == 0 {
                pps.chroma_qp_index_offset
            } else {
                pps.second_chroma_qp_index_offset
                    .unwrap_or(pps.chroma_qp_index_offset)
            };
            let qp_c = chroma_qp(mb.qp, offset);
            let dc = chroma_dc(
                mb.chroma_dc[comp]
                    .map(|b| b.coeffs.as_slice())
                    .unwrap_or(&[]),
                qp_c,
            );
            // Neighbours and prediction come from the
            // component plane before this macroblock's
            // chroma is written.
            let (nb, pred) = {
                let plane = if comp == 0 { &self.cb } else { &self.cr };
                let nb = self.chroma_neighbours(plane, mb_x, mb_y, addr, slice_index);
                let pred = predict_intra_chroma(mode, &nb);
                (nb, pred)
            };
            let _ = nb;
            for idx in 0..4 {
                let (bx, by) = (idx % 2, idx / 2);
                let mut coeffs = [0i32; 16];
                coeffs[0] = dc[idx];
                if let Some(block) = &mb.chroma_ac[comp][idx] {
                    let mut scan = [0i32; 16];
                    for (k, &v) in block.coeffs.iter().take(15).enumerate() {
                        scan[k + 1] = v;
                    }
                    let raster = unscan_4x4(&scan);
                    coeffs[1..].copy_from_slice(&raster[1..]);
                }
                let residual = residual_4x4(coeffs, qp_c, true);
                let mut pred_block = [0u8; 16];
                for row in 0..4 {
                    pred_block[row * 4..row * 4 + 4]
                        .copy_from_slice(&pred[(by * 4 + row) * 8 + bx * 4..][..4]);
                }
                let plane = if comp == 0 {
                    &mut self.cb
                } else {
                    &mut self.cr
                };
                Self::add_block(
                    plane,
                    cw,
                    mb_x * 8 + bx * 4,
                    mb_y * 8 + by * 4,
                    4,
                    &pred_block,
                    &residual,
                );
            }
        }
        Ok(())
    }
}

fn check_picture(sps: &Sps, pps: &Pps) -> DecodeResult<(usize, usize)> {
    if sps.chroma_format_idc != 1 || sps.separate_colour_plane {
        return Err(DecodeError::Unsupported(format!(
            "H.264 reconstruction for chroma_format_idc {} (only 4:2:0)",
            sps.chroma_format_idc
        )));
    }
    if sps.bit_depth_luma != 8 || sps.bit_depth_chroma != 8 {
        return Err(DecodeError::Unsupported(format!(
            "H.264 reconstruction for {}-bit samples (only 8-bit)",
            sps.bit_depth_luma
        )));
    }
    if !sps.frame_mbs_only {
        return Err(DecodeError::Unsupported(
            "H.264 field/MBAFF picture reconstruction".into(),
        ));
    }
    if sps.seq_scaling_matrix_present || pps.pic_scaling_matrix_present {
        return Err(DecodeError::Unsupported(
            "H.264 custom scaling lists (values not retained by the SPS/PPS parser)".into(),
        ));
    }
    if pps.num_slice_groups > 1 {
        return Err(DecodeError::Unsupported(
            "H.264 flexible macroblock ordering (slice groups)".into(),
        ));
    }
    if sps.width_mbs == 0
        || sps.height_map_units == 0
        || sps.width_mbs > 1024
        || sps.height_map_units > 1024
    {
        return Err(DecodeError::Invalid(
            "picture size in macroblocks implausible".into(),
        ));
    }
    Ok((sps.width_mbs as usize, sps.height_map_units as usize))
}

fn reconstruct<'a>(
    sps: &Sps,
    pps: &Pps,
    slices: impl Iterator<Item = (bool, bool, SliceDeblock, Vec<MbView<'a>>)>,
) -> DecodeResult<ReconFrame> {
    let (mb_w, mb_h) = check_picture(sps, pps)?;
    let (width, height) = (mb_w * 16, mb_h * 16);
    let mut builder = Builder {
        mb_w,
        mb_h,
        width,
        height,
        luma: vec![0; width * height],
        cb: vec![0; width * height / 4],
        cr: vec![0; width * height / 4],
        slice_of_mb: vec![None; mb_w * mb_h],
        mbs: vec![None; mb_w * mb_h],
    };
    for (slice_index, (is_i_slice, field_pic, deblock, mbs)) in slices.enumerate() {
        if !is_i_slice {
            return Err(DecodeError::Unsupported(
                "H.264 non-I slice reconstruction (inter prediction not implemented)".into(),
            ));
        }
        if field_pic {
            return Err(DecodeError::Unsupported(
                "H.264 field picture reconstruction".into(),
            ));
        }
        for mb in &mbs {
            builder.reconstruct_mb(mb, pps, slice_index, deblock)?;
        }
    }
    if builder.mbs.iter().any(|m| m.is_none()) {
        return Err(DecodeError::Invalid(
            "I picture slices do not cover every macroblock".into(),
        ));
    }
    Ok(ReconFrame {
        width,
        height,
        luma: builder.luma,
        cb: builder.cb,
        cr: builder.cr,
        macroblocks: builder
            .mbs
            .into_iter()
            .map(|m| m.expect("checked"))
            .collect(),
    })
}

/// Reconstruct an I picture (prior to deblocking) from
/// its parsed CAVLC slices. All slices of the picture
/// must be supplied; macroblocks may arrive in slice
/// order. Inter macroblocks, field pictures, custom
/// scaling lists, and non-4:2:0 / non-8-bit pictures are
/// refused by name.
pub fn reconstruct_cavlc_i_picture(
    sps: &Sps,
    pps: &Pps,
    slices: &[CavlcSlice],
) -> DecodeResult<ReconFrame> {
    reconstruct(
        sps,
        pps,
        slices.iter().map(|slice| {
            (
                slice.header.slice_type == SliceType::I,
                slice.header.field_pic,
                SliceDeblock {
                    idc: slice.header.disable_deblocking_filter_idc.unwrap_or(0),
                    offset_a: slice.header.slice_alpha_c0_offset_div2 * 2,
                    offset_b: slice.header.slice_beta_offset_div2 * 2,
                },
                slice
                    .macroblocks
                    .iter()
                    .map(|mb| MbView {
                        addr: mb.addr,
                        kind: mb.kind,
                        intra4x4_modes: mb.intra4x4_modes,
                        transform_size_8x8: mb.transform_size_8x8,
                        intra8x8_modes: mb.intra8x8_modes,
                        intra_chroma_pred_mode: mb.intra_chroma_pred_mode,
                        coded_block_pattern: mb.coded_block_pattern,
                        qp: mb.qp,
                        intra16_dc: mb.intra16_dc.as_ref(),
                        luma_blocks: &mb.luma_blocks,
                        luma8x8_blocks: &mb.luma8x8_blocks,
                        chroma_dc: [mb.chroma_dc[0].as_ref(), mb.chroma_dc[1].as_ref()],
                        chroma_ac: [&mb.chroma_ac[0], &mb.chroma_ac[1]],
                        pcm_samples: &mb.pcm_samples,
                    })
                    .collect(),
            )
        }),
    )
}

/// Reconstruct an I picture (prior to deblocking) from
/// its parsed CABAC slices; same limits as
/// [`reconstruct_cavlc_i_picture`].
pub fn reconstruct_cabac_i_picture(
    sps: &Sps,
    pps: &Pps,
    slices: &[CabacSlice],
) -> DecodeResult<ReconFrame> {
    reconstruct(
        sps,
        pps,
        slices.iter().map(|slice| {
            (
                slice.header.slice_type == SliceType::I,
                slice.header.field_pic,
                SliceDeblock {
                    idc: slice.header.disable_deblocking_filter_idc.unwrap_or(0),
                    offset_a: slice.header.slice_alpha_c0_offset_div2 * 2,
                    offset_b: slice.header.slice_beta_offset_div2 * 2,
                },
                slice
                    .macroblocks
                    .iter()
                    .map(|mb| MbView {
                        addr: mb.addr,
                        kind: mb.kind,
                        intra4x4_modes: mb.intra4x4_modes,
                        transform_size_8x8: mb.transform_size_8x8,
                        intra8x8_modes: mb.intra8x8_modes,
                        intra_chroma_pred_mode: mb.intra_chroma_pred_mode,
                        coded_block_pattern: mb.coded_block_pattern,
                        qp: mb.qp,
                        intra16_dc: mb.intra16_dc.as_ref(),
                        luma_blocks: &mb.luma_blocks,
                        luma8x8_blocks: &mb.luma8x8_blocks,
                        chroma_dc: [mb.chroma_dc[0].as_ref(), mb.chroma_dc[1].as_ref()],
                        chroma_ac: [&mb.chroma_ac[0], &mb.chroma_ac[1]],
                        pcm_samples: &[],
                    })
                    .collect(),
            )
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nb() -> IntraNeighbours {
        // Distinct neighbour values so every mode's source
        // samples are identifiable: top = 10,20,...,
        // left = 100,110,..., corner = 5.
        let mut top = [0u8; 16];
        let mut left = [0u8; 16];
        for i in 0..16 {
            top[i] = (10 + 10 * i) as u8;
            left[i] = (100 + 5 * i) as u8;
        }
        IntraNeighbours {
            top,
            left,
            corner: 5,
            top_available: true,
            left_available: true,
            corner_available: true,
            top_right_available: true,
        }
    }

    #[test]
    fn intra_4x4_modes() {
        let n = nb();
        // Vertical / Horizontal copy the edge samples.
        assert_eq!(&predict_intra_4x4(0, &n)[..4], &[10, 20, 30, 40]);
        assert_eq!(predict_intra_4x4(1, &n)[4], 105);
        // DC: (10+20+30+40 + 100+105+110+115 + 4) >> 3 = 66.
        assert!(predict_intra_4x4(2, &n).iter().all(|&v| v == 66));
        // DC availability fallbacks.
        let mut top_only = n;
        top_only.left_available = false;
        assert!(predict_intra_4x4(2, &top_only).iter().all(|&v| v == 25));
        assert!(predict_intra_4x4(2, &IntraNeighbours::none())
            .iter()
            .all(|&v| v == 128));
        // Diagonal_Down_Left corner sample uses the
        // (p[6]+3*p[7]+2)>>2 rule: (70+240+2)>>2 = 78.
        assert_eq!(predict_intra_4x4(3, &n)[15], 78);
        assert_eq!(
            predict_intra_4x4(3, &n)[0] as i32,
            (10i32 + 40 + 30 + 2) >> 2
        );
        // Diagonal_Down_Right: (0,0) straddles the corner:
        // (100 + 2*5 + 10 + 2) >> 2 = 30; constant along
        // x-y diagonals.
        let ddr = predict_intra_4x4(4, &n);
        assert_eq!(ddr[0], 30);
        assert_eq!(ddr[5], ddr[0]);
        assert_eq!(ddr[3] as i32, (20i32 + 60 + 40 + 2) >> 2);
        assert_eq!(ddr[12] as i32, (115i32 + 220 + 105 + 2) >> 2);
        // Vertical_Right (0,0): (corner+top0+1)>>1 = 8.
        assert_eq!(predict_intra_4x4(5, &n)[0], 8);
        // Horizontal_Down (0,0) mirrors it.
        assert_eq!(predict_intra_4x4(6, &n)[0] as i32, (5i32 + 100 + 1) >> 1);
        // Vertical_Left (3,3): (top4 + 2*top5 + top6 + 2)>>2.
        assert_eq!(
            predict_intra_4x4(7, &n)[15] as i32,
            (50i32 + 120 + 70 + 2) >> 2
        );
        // Horizontal_Up: zHU = x + 2y = 5 at (1,2) uses
        // (left2 + 3*left3 + 2)>>2; zHU > 5 repeats the
        // last left sample.
        let hu = predict_intra_4x4(8, &n);
        assert_eq!(hu[9] as i32, (110i32 + 345 + 2) >> 2);
        assert_eq!(hu[12], 115);
        assert_eq!(hu[15], 115);
        // Above-right unavailable: E..H substitute D, so
        // DDL (3,3) becomes (40 + 120 + 2) >> 2 = 40.
        let mut no_tr = n;
        no_tr.top_right_available = false;
        assert_eq!(predict_intra_4x4(3, &no_tr)[15], 40);
    }

    #[test]
    fn intra_8x8_filtering_and_modes() {
        // Flat neighbours stay flat through the filter for
        // every mode.
        let flat = IntraNeighbours {
            top: [90; 16],
            left: [90; 16],
            corner: 90,
            top_available: true,
            left_available: true,
            corner_available: true,
            top_right_available: true,
        };
        for mode in 0..=8 {
            assert!(predict_intra_8x8(mode, &flat).iter().all(|&v| v == 90));
        }
        // DC with distinct neighbours: filtered top[0..8]
        // and left[0..8] averages. Filtered top =
        // [(5+20+20+2)>>2, 20, 30, ..., 80] (linear ramp is
        // preserved), filtered left = [(5+200+105+2)>>2,
        // 105, 110, ..., (3*135+130+2)>>2].
        let n = nb();
        let (ft, fl, corner) = filter_8x8_neighbours(&n);
        assert_eq!(corner as i32, (100i32 + 10 + 10 + 2) >> 2);
        assert_eq!(ft[0], 11);
        assert_eq!(&ft[1..8], &[20, 30, 40, 50, 60, 70, 80]);
        assert_eq!(fl[0], 78);
        assert_eq!(fl[7] as i32, (405i32 + 130 + 2) >> 2);
        let dc = predict_intra_8x8(2, &n);
        let expect = ((11 + 20 + 30 + 40 + 50 + 60 + 70 + 80)
            + (78 + 105 + 110 + 115 + 120 + 125 + 130 + 133)
            + 8)
            >> 4;
        assert!(dc.iter().all(|&v| v as i32 == expect));
    }

    #[test]
    fn intra_16x16_and_chroma() {
        let n = nb();
        assert_eq!(&predict_intra_16x16(0, &n)[..4], &[10, 20, 30, 40]);
        assert_eq!(predict_intra_16x16(1, &n)[16], 105);
        // DC both edges: (sum top + sum left + 16) >> 5.
        let top_sum: i32 = n.top.iter().map(|&s| s as i32).sum();
        let left_sum: i32 = n.left.iter().map(|&s| s as i32).sum();
        assert!(predict_intra_16x16(2, &n)
            .iter()
            .all(|&v| v as i32 == (top_sum + left_sum + 16) >> 5));
        // Plane on a linear ramp continues the ramp:
        // top[x] = 10+10x, left[y] = 100+5y gives
        // pred[x,y] = clip(160 + 10*(x-7)... ) — check the
        // gradient direction and clipping instead of a
        // fragile closed form: right column > left column,
        // bottom row > top row.
        let plane = predict_intra_16x16(3, &n);
        assert!(plane[15] > plane[0]);
        assert!(plane[15 * 16] > plane[0]);
        // Chroma DC quadrants.
        let c = predict_intra_chroma(0, &n);
        // Upper-left: ((10+20+30+40)+(100+105+110+115)+4)>>3.
        assert_eq!(c[0], 66);
        // Upper-right: (50+60+70+80+2)>>2 = 65.
        assert_eq!(c[4], 65);
        // Lower-left: (120+125+130+135+2)>>2 = 128.
        assert_eq!(c[32], 128);
        // Lower-right: ((50+60+70+80)+(120+125+130+135)+4)>>3.
        assert_eq!(c[36] as i32, (260i32 + 510 + 4) >> 3);
        // Chroma DC fallbacks at the picture corner.
        assert!(predict_intra_chroma(0, &IntraNeighbours::none())
            .iter()
            .all(|&v| v == 128));
        let mut left_only = n;
        left_only.top_available = false;
        let c = predict_intra_chroma(0, &left_only);
        assert_eq!(c[4] as i32, (100i32 + 105 + 110 + 115 + 2) >> 2);
        // Horizontal / Vertical / Plane.
        assert_eq!(predict_intra_chroma(1, &n)[8], 105);
        assert_eq!(predict_intra_chroma(2, &n)[1], 20);
        let cp = predict_intra_chroma(3, &n);
        assert!(cp[7] > cp[0] && cp[56] > cp[0]);
    }

    // Reconstruction fixtures (FFmpeg 8.1.2 libx264,
    // deblocking disabled with no-deblock=1 so the
    // pre-deblocking reconstruction can be compared
    // sample-exactly against FFmpeg's decoded YUV):
    // - baseline: Constrained Baseline CAVLC, testsrc2
    //   64x48, 1 frame, qp 28, coder 0.
    // - high8x8: High CAVLC, gradients 128x96 seed 0,
    //   1 frame, qp 24, 8x8dct=1 (Intra_8x8 chosen).
    // - cabac: High CABAC, testsrc2 128x96, 1 frame,
    //   qp 28, 8x8dct=1.
    // Expected values are FNV-1a 64 hashes of FFmpeg's
    // `-f rawvideo -pix_fmt yuv420p` output for each.
    const RECON_BASE_MP4: &[u8] =
        include_bytes!("../tests/fixtures/tone-h264-recon-baseline-nodeblock.mp4");
    const RECON_8X8_MP4: &[u8] =
        include_bytes!("../tests/fixtures/tone-h264-recon-high8x8-nodeblock.mp4");
    const RECON_CABAC_MP4: &[u8] =
        include_bytes!("../tests/fixtures/tone-h264-recon-cabac-nodeblock.mp4");

    fn fnv1a(data: &[u8]) -> u64 {
        let mut h = 0xcbf29ce484222325u64;
        for &b in data {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }

    /// Minimal MP4 walk for the single-sample fixtures:
    /// avcC record plus the first sample's NAL units.
    fn fixture_nals(data: &[u8]) -> (crate::h264::AvccConfig, Vec<Vec<u8>>) {
        fn boxes<'a>(d: &'a [u8], mut s: usize, e: usize) -> Vec<(&'a [u8], usize, usize)> {
            let mut out = Vec::new();
            while s + 8 <= e {
                let sz = u32::from_be_bytes(d[s..s + 4].try_into().unwrap()) as usize;
                if sz < 8 || s + sz > e {
                    break;
                }
                out.push((&d[s + 4..s + 8], s + 8, s + sz));
                s += sz;
            }
            out
        }
        fn find<'a>(d: &'a [u8], path: &[&[u8]], s: usize, e: usize) -> Vec<(usize, usize)> {
            let mut out = Vec::new();
            for (typ, a, b) in boxes(d, s, e) {
                if typ == path[0] {
                    if path.len() == 1 {
                        out.push((a, b));
                    } else {
                        out.extend(find(d, &path[1..], a, b));
                    }
                }
            }
            out
        }
        let stsd = find(
            data,
            &[b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd"],
            0,
            data.len(),
        )[0];
        let entry = stsd.0 + 8;
        let entry_size = u32::from_be_bytes(data[entry..entry + 4].try_into().unwrap()) as usize;
        let avcc = boxes(data, entry + 8 + 78, entry + entry_size)
            .into_iter()
            .find(|(t, _, _)| *t == b"avcC")
            .map(|(_, a, b)| data[a..b].to_vec())
            .expect("avcC present");
        let avcc = crate::h264::parse_avcc(&avcc).unwrap();
        let stsz = find(
            data,
            &[b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsz"],
            0,
            data.len(),
        )[0];
        let sample_size =
            u32::from_be_bytes(data[stsz.0 + 4..stsz.0 + 8].try_into().unwrap()) as usize;
        let size = if sample_size != 0 {
            sample_size
        } else {
            u32::from_be_bytes(data[stsz.0 + 12..stsz.0 + 16].try_into().unwrap()) as usize
        };
        let mdat = find(data, &[b"mdat"], 0, data.len())[0];
        let sample = &data[mdat.0..mdat.0 + size];
        let nals = crate::h264::split_length_prefixed(sample, avcc.length_size)
            .unwrap()
            .into_iter()
            .map(|n| n.to_vec())
            .collect();
        (avcc, nals)
    }

    fn fixture_sps_pps(avcc: &crate::h264::AvccConfig) -> (crate::h264::Sps, crate::h264::Pps) {
        let sps = crate::h264::parse_sps(&avcc.sps_nals[0]).unwrap();
        let pps = crate::h264::parse_pps(&avcc.pps_nals[0], Some(&sps)).unwrap();
        (sps, pps)
    }

    #[test]
    fn reconstruct_baseline_cavlc_matches_ffmpeg() {
        let (avcc, nals) = fixture_nals(RECON_BASE_MP4);
        let (sps, pps) = fixture_sps_pps(&avcc);
        assert!(!sps.seq_scaling_matrix_present && !pps.pic_scaling_matrix_present);
        let slices: Vec<_> = nals
            .iter()
            .filter(|n| {
                matches!(
                    crate::h264::parse_nal_header(n).unwrap().nal_type,
                    crate::h264::NalType::Slice | crate::h264::NalType::IdrSlice
                )
            })
            .map(|n| crate::h264::parse_cavlc_i_slice(n, &[sps.clone()], &[pps.clone()]).unwrap())
            .collect();
        assert_eq!(slices.len(), 1);
        let frame = reconstruct_cavlc_i_picture(&sps, &pps, &slices).unwrap();
        assert_eq!((frame.width, frame.height), (64, 48));
        assert_eq!(&frame.luma[..8], &[73, 72, 76, 76, 75, 75, 75, 75]);
        assert_eq!(fnv1a(&frame.to_yuv420()), 0xb223fe89567a8f8e);
    }

    #[test]
    fn reconstruct_high_8x8_cavlc_matches_ffmpeg() {
        let (avcc, nals) = fixture_nals(RECON_8X8_MP4);
        let (sps, pps) = fixture_sps_pps(&avcc);
        let slices: Vec<_> = nals
            .iter()
            .filter(|n| {
                matches!(
                    crate::h264::parse_nal_header(n).unwrap().nal_type,
                    crate::h264::NalType::Slice | crate::h264::NalType::IdrSlice
                )
            })
            .map(|n| crate::h264::parse_cavlc_i_slice(n, &[sps.clone()], &[pps.clone()]).unwrap())
            .collect();
        // The fixture really exercises Intra_8x8.
        assert!(slices[0].macroblocks.iter().any(|mb| mb.transform_size_8x8));
        let frame = reconstruct_cavlc_i_picture(&sps, &pps, &slices).unwrap();
        assert_eq!((frame.width, frame.height), (128, 96));
        assert_eq!(fnv1a(&frame.to_yuv420()), 0x7f53fdc5c6800ffb);
    }

    #[test]
    fn reconstruct_cabac_matches_ffmpeg() {
        let (avcc, nals) = fixture_nals(RECON_CABAC_MP4);
        let (sps, pps) = fixture_sps_pps(&avcc);
        let slices: Vec<_> = nals
            .iter()
            .filter(|n| {
                matches!(
                    crate::h264::parse_nal_header(n).unwrap().nal_type,
                    crate::h264::NalType::Slice | crate::h264::NalType::IdrSlice
                )
            })
            .map(|n| crate::h264::parse_cabac_i_slice(n, &[sps.clone()], &[pps.clone()]).unwrap())
            .collect();
        let frame = reconstruct_cabac_i_picture(&sps, &pps, &slices).unwrap();
        assert_eq!((frame.width, frame.height), (128, 96));
        assert_eq!(fnv1a(&frame.to_yuv420()), 0xfaaba12110604237);
    }

    // Deblocking-enabled counterparts of the fixtures
    // above (same recipes without no-deblock=1; the
    // CABAC one also sets x264 deblock=-2,2 so the slice
    // alpha/beta offsets are exercised). Expected values
    // are FNV-1a 64 hashes of FFmpeg's decoded YUV.
    const DEBLOCK_BASE_MP4: &[u8] =
        include_bytes!("../tests/fixtures/tone-h264-recon-baseline-deblock.mp4");
    const DEBLOCK_8X8_MP4: &[u8] =
        include_bytes!("../tests/fixtures/tone-h264-recon-high8x8-deblock.mp4");
    const DEBLOCK_CABAC_MP4: &[u8] =
        include_bytes!("../tests/fixtures/tone-h264-recon-cabac-deblock.mp4");

    fn cavlc_slices(
        data: &[u8],
    ) -> (
        crate::h264::Sps,
        crate::h264::Pps,
        Vec<crate::h264::CavlcSlice>,
    ) {
        let (avcc, nals) = fixture_nals(data);
        let (sps, pps) = fixture_sps_pps(&avcc);
        let slices = nals
            .iter()
            .filter(|n| {
                matches!(
                    crate::h264::parse_nal_header(n).unwrap().nal_type,
                    crate::h264::NalType::Slice | crate::h264::NalType::IdrSlice
                )
            })
            .map(|n| crate::h264::parse_cavlc_i_slice(n, &[sps.clone()], &[pps.clone()]).unwrap())
            .collect();
        (sps, pps, slices)
    }

    #[test]
    fn deblock_baseline_cavlc_matches_ffmpeg() {
        let (sps, pps, slices) = cavlc_slices(DEBLOCK_BASE_MP4);
        assert_ne!(slices[0].header.disable_deblocking_filter_idc, Some(1));
        let mut frame = reconstruct_cavlc_i_picture(&sps, &pps, &slices).unwrap();
        frame.deblock();
        assert_eq!(fnv1a(&frame.to_yuv420()), 0x343e97e35a6e54cd);
    }

    #[test]
    fn deblock_high_8x8_cavlc_matches_ffmpeg() {
        let (sps, pps, slices) = cavlc_slices(DEBLOCK_8X8_MP4);
        assert!(slices[0].macroblocks.iter().any(|mb| mb.transform_size_8x8));
        let mut frame = reconstruct_cavlc_i_picture(&sps, &pps, &slices).unwrap();
        frame.deblock();
        assert_eq!(fnv1a(&frame.to_yuv420()), 0x4639c278ecaaa6d2);
    }

    #[test]
    fn deblock_cabac_offsets_match_ffmpeg() {
        let (avcc, nals) = fixture_nals(DEBLOCK_CABAC_MP4);
        let (sps, pps) = fixture_sps_pps(&avcc);
        let slices: Vec<_> = nals
            .iter()
            .filter(|n| {
                matches!(
                    crate::h264::parse_nal_header(n).unwrap().nal_type,
                    crate::h264::NalType::Slice | crate::h264::NalType::IdrSlice
                )
            })
            .map(|n| crate::h264::parse_cabac_i_slice(n, &[sps.clone()], &[pps.clone()]).unwrap())
            .collect();
        // x264 deblock=-2,2 signals these div2 offsets.
        assert_eq!(slices[0].header.slice_alpha_c0_offset_div2, -2);
        assert_eq!(slices[0].header.slice_beta_offset_div2, 2);
        let mut frame = reconstruct_cabac_i_picture(&sps, &pps, &slices).unwrap();
        frame.deblock();
        assert_eq!(fnv1a(&frame.to_yuv420()), 0x300cb1a90b864122);
    }

    #[test]
    fn deblock_disabled_slice_is_unchanged() {
        let (sps, pps, slices) = cavlc_slices(RECON_BASE_MP4);
        assert_eq!(slices[0].header.disable_deblocking_filter_idc, Some(1));
        let mut frame = reconstruct_cavlc_i_picture(&sps, &pps, &slices).unwrap();
        let before = frame.to_yuv420();
        frame.deblock();
        assert_eq!(frame.to_yuv420(), before);
    }

    #[test]
    fn deblock_edge_units() {
        // QP 28 both sides: alpha = 20, beta = 7.
        let p = [100, 100, 100, 100];
        let q = [110, 110, 110, 110];
        // bS 0 never filters; a step at/above alpha
        // never filters.
        assert_eq!(
            filter_edge_samples(p, q, 0, false, 28, 28, 0, 0),
            ([100, 100, 100], [110, 110, 110])
        );
        assert_eq!(
            filter_edge_samples(p, [130, 130, 130, 130], 4, false, 28, 28, 0, 0).0[0],
            100
        );
        // Weak (bS 3): tC0 = 2, tC = 4, delta clipped
        // from 5 to 4; p1/q1 adjusted by clipped 2.
        assert_eq!(
            filter_edge_samples(p, q, 3, false, 28, 28, 0, 0),
            ([104, 102, 100], [106, 108, 110])
        );
        // Chroma style: tC = tC0 + 1 = 3, p1/q1 kept.
        assert_eq!(
            filter_edge_samples(p, q, 3, true, 28, 28, 0, 0),
            ([103, 100, 100], [107, 110, 110])
        );
        // Strong (bS 4), step too large for the long
        // filter ((alpha>>2)+2 = 7 <= 10): short form.
        assert_eq!(
            filter_edge_samples(p, q, 4, false, 28, 28, 0, 0),
            ([103, 100, 100], [108, 110, 110])
        );
        // Strong long filter for a small step.
        let q = [104, 104, 104, 104];
        assert_eq!(
            filter_edge_samples(p, q, 4, false, 28, 28, 0, 0),
            ([102, 101, 101], [103, 103, 104])
        );
    }

    #[test]
    fn deblock_slice_boundary_idc2() {
        let mb = |slice_index: usize, idc: u32| ReconMb {
            qp: 28,
            intra: true,
            i_pcm: false,
            chroma_qp: [28, 28],
            coded_block_pattern: 0,
            transform_size_8x8: false,
            slice_index,
            luma_nonzero_blocks: [false; 16],
            luma8_nonzero_blocks: [false; 4],
            disable_deblocking_filter_idc: idc,
            filter_offset_a: 0,
            filter_offset_b: 0,
        };
        let make = |idc: u32| {
            let mut luma = vec![100u8; 32 * 16];
            for row in luma.chunks_exact_mut(32) {
                row[16..].fill(110);
            }
            ReconFrame {
                width: 32,
                height: 16,
                luma,
                cb: vec![128; 16 * 8],
                cr: vec![128; 16 * 8],
                macroblocks: vec![mb(0, idc), mb(1, idc)],
            }
        };
        // idc 2: the macroblock edge is a slice boundary
        // and stays sharp.
        let mut frame = make(2);
        frame.deblock();
        assert_eq!((frame.luma[15], frame.luma[16]), (100, 110));
        // idc 0: the same edge is strong-filtered.
        let mut frame = make(0);
        frame.deblock();
        assert_eq!((frame.luma[15], frame.luma[16]), (103, 108));
    }

    #[test]
    fn residual_transform_units() {
        // Zero coefficients give zero residual at any QP.
        assert!(residual_4x4([0; 16], 28, false).iter().all(|&v| v == 0));
        assert!(residual_8x8([0; 64], 28).iter().all(|&v| v == 0));
        // DC-only 4x4 at QP 28: d00 = 1 * (16 * 16) << 0
        // = 256 (qP%6 = 4, normAdjust even/even = 16,
        // default weightScale 16); the inverse transform
        // spreads it flat: (256 + 32) >> 6 = 4.
        let mut coeffs = [0i32; 16];
        coeffs[0] = 1;
        let r = residual_4x4(coeffs, 28, false);
        assert!(r.iter().all(|&v| v == r[0]));
        assert_eq!(r[0], 4);
        // Chroma QP table spot checks (Table 8-15).
        assert_eq!(chroma_qp(28, -2), 26);
        assert_eq!(chroma_qp(40, 0), 36);
        assert_eq!(chroma_qp(51, 12), 39);
        assert_eq!(chroma_qp(0, -12), 0);
        // Zigzag scans are permutations.
        let mut seen = [false; 64];
        for &p in &zigzag_8x8() {
            assert!(!seen[p]);
            seen[p] = true;
        }
        assert_eq!(&zigzag_8x8()[..6], &[0, 1, 8, 16, 9, 2]);
    }

    #[test]
    fn hostile_levels_and_qp_do_not_panic() {
        // CABAC levels reach 2^20; at QP 51 the i32
        // scaling shifts overflowed. Extreme public-API
        // inputs must clamp, not panic.
        let big = [1 << 20; 16];
        let _ = residual_4x4(big, 51, false);
        let _ = residual_4x4([i32::MAX; 16], i32::MAX, false);
        let _ = residual_4x4([i32::MIN; 16], i32::MIN, true);
        let _ = residual_8x8([1 << 20; 64], 51);
        let _ = residual_8x8([i32::MAX; 64], 51);
        let _ = scale_intra16_dc(intra16_dc(&[1 << 20; 16]), 51);
        let _ = chroma_dc(&[1 << 20; 4], 51);
        assert_eq!(chroma_qp(i32::MAX, i32::MAX), 39);
        assert_eq!(chroma_qp(i32::MIN, i32::MIN), 0);
        // Dimension cap mirrors the SPS parser bound.
        let (avcc, _nals) = fixture_nals(RECON_BASE_MP4);
        let (mut sps, pps) = fixture_sps_pps(&avcc);
        sps.width_mbs = 2000;
        assert!(check_picture(&sps, &pps).is_err());
        sps.width_mbs = 0;
        assert!(check_picture(&sps, &pps).is_err());
    }
}
