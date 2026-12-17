//! HE-AAC Spectral Band Replication, stage 1: parsing of
//! the `sbr_extension_data` payload carried in AAC
//! `fill_element`s (extension types `EXT_SBR_DATA` = 13 and
//! `EXT_SBR_DATA_CRC` = 14, ISO/IEC 14496-3 §4.6.18).
//!
//! What is real here: the optional 10-bit CRC field (located,
//! not verified — the CRC covers the whole SBR payload and
//! verification lands with envelope decoding), the
//! `bs_header_flag` / `sbr_header` fields with the spec
//! defaults for the extra-1/extra-2 groups, and for single
//! and channel-pair elements the `bs_data_extra` reserved
//! bits, coupling flag, the full `sbr_grid` syntax for all
//! four frame classes (FIXFIX/FIXVAR/VARFIX/VARVAR: variable
//! borders, relative borders, transient pointer, per-envelope
//! frequency resolution) and `sbr_dtdf` (envelope/noise
//! delta-coding flags). Envelope counts are validated
//! against the class limits (FIXFIX 1/2/4, VARVAR at most 5).
//! Stage 2 (this round): master frequency-band table
//! derivation from a parsed header plus the SBR output
//! sample rate (ISO/IEC 14496-3 \u00a74.6.18.3.2): start/stop
//! QMF bands k0/k2 from the normative per-rate tables
//! (stop_freq 14/15 mean 2*k0/3*k0, capped at 64), the
//! linear (freq_scale 0) and log (freq_scale 1/2/3 =
//! 12/10/8 bands per octave, two-region warp above
//! k2/k0 > 2.2449 when alter_scale is set) master tables,
//! the derived high/low-resolution envelope border tables
//! after bs_xover_band, and the noise-band count. Invalid
//! combinations (k2 <= k0, span over the per-rate limit,
//! crossover past the master table or above QMF band 32 in
//! dual-rate operation, zero-width log bands) are refused
//! by name instead of producing a table.
//!
//! What is not: everything after `sbr_dtdf` — inverse
//! filtering modes, envelope and noise-floor Huffman data,
//! sinusoidal coding, the `sbr_extension` container (which
//! is where Parametric Stereo data rides for HE-AAC v2),
//! noise/limiter border tables, QMF analysis / HF
//! generation / adjustment. Those need the SBR Huffman
//! tables, so this stage stops at
//! a named boundary and reports how many payload bits remain
//! unparsed. No HE-AAC PCM is claimed anywhere: callers see
//! SBR presence via
//! [`crate::aac_spectral::AacUnappliedTools::sbr`].
//!
//! Fixture provenance: no HE-AAC encoder is available on the
//! build VM (ffmpeg 8.1.2's native AAC encoder is LC-only;
//! no libfdk-aac/faac), so tests use synthetic spec-syntax
//! bitstreams built by a test writer, the same approach as
//! the synthetic blocks in [`crate::aac_spectral`]. A real
//! encoder-produced HE-AAC fixture is still owed before
//! envelope decoding can be cross-checked end to end.

use crate::decoder::{DecodeError, DecodeResult};

/// `fill_element` extension type for SBR data.
pub const EXT_SBR_DATA: u8 = 13;
/// `fill_element` extension type for SBR data with CRC.
pub const EXT_SBR_DATA_CRC: u8 = 14;

/// Parsed `sbr_header`. Fields from the extra groups carry
/// the spec defaults when the group is absent
/// (freq_scale 2, alter_scale 1, noise_bands 2;
/// limiter_bands 2, limiter_gains 2, interpol_freq 1,
/// smoothing_mode 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SbrHeader {
    /// Envelope amplitude resolution: true = 1.5 dB steps,
    /// false = 3 dB steps. Forced to 3 dB for a single
    /// FIXFIX envelope regardless of this flag.
    pub amp_res: bool,
    pub start_freq: u8,
    pub stop_freq: u8,
    pub xover_band: u8,
    pub header_extra_1: bool,
    pub header_extra_2: bool,
    pub freq_scale: u8,
    pub alter_scale: bool,
    pub noise_bands: u8,
    pub limiter_bands: u8,
    pub limiter_gains: u8,
    pub interpol_freq: bool,
    pub smoothing_mode: bool,
}

/// `bs_frame_class` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SbrFrameClass {
    FixFix,
    FixVar,
    VarFix,
    VarVar,
}

impl SbrFrameClass {
    pub fn from_bits(bits: u8) -> Self {
        match bits {
            0 => Self::FixFix,
            1 => Self::FixVar,
            2 => Self::VarFix,
            _ => Self::VarVar,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::FixFix => "FIXFIX",
            Self::FixVar => "FIXVAR",
            Self::VarFix => "VARFIX",
            Self::VarVar => "VARVAR",
        }
    }
}

/// One channel's parsed `sbr_grid` + `sbr_dtdf`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbrChannelGrid {
    pub frame_class: SbrFrameClass,
    pub num_env: usize,
    /// Noise-floor envelopes: 2 when `num_env > 1`, else 1.
    pub num_noise: usize,
    /// Raw `bs_var_bord_0` (VARFIX/VARVAR only).
    pub var_bord_0: Option<u8>,
    /// Raw `bs_var_bord_1` (FIXVAR/VARVAR only).
    pub var_bord_1: Option<u8>,
    /// Raw `bs_rel_bord_0` entries (VARFIX/VARVAR).
    pub rel_bord_0: Vec<u8>,
    /// Raw `bs_rel_bord_1` entries (FIXVAR/VARVAR).
    pub rel_bord_1: Vec<u8>,
    /// Transient pointer (variable classes only); 0 = none.
    pub pointer: Option<u8>,
    /// Per-envelope frequency resolution (true = high),
    /// `num_env` entries in envelope order. FIXFIX carries a
    /// single bit replicated over all envelopes; FIXVAR
    /// transmits them in reverse envelope order and they are
    /// un-reversed here.
    pub freq_res: Vec<bool>,
    /// `bs_df_env`: per-envelope delta-coding flags
    /// (true = delta in frequency, false = delta in time).
    pub df_env: Vec<bool>,
    /// `bs_df_noise`: per-noise-envelope delta flags.
    pub df_noise: Vec<bool>,
}

/// A parsed stage-1 `sbr_extension_data` payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbrExtension {
    /// True when the payload used `EXT_SBR_DATA_CRC`.
    pub crc_present: bool,
    /// The 10-bit CRC field when present (not verified yet).
    pub crc_bits: Option<u16>,
    /// Header when `bs_header_flag` was set in this payload;
    /// absent means the previous header stays in force.
    pub header: Option<SbrHeader>,
    /// Channel-pair coupling flag (`None` for single channel).
    pub coupling: Option<bool>,
    /// Per-channel grid/dtdf, 1 or 2 entries. For a coupled
    /// pair the second entry mirrors the first grid with its
    /// own dtdf flags, as transmitted.
    pub channels: Vec<SbrChannelGrid>,
    /// Bits consumed by the stage-1 syntax.
    pub bits_consumed: usize,
    /// Payload bits after `sbr_dtdf` (inverse filtering,
    /// envelope/noise Huffman data, sinusoidals, extension
    /// container, fill) — not parsed in this stage.
    pub unparsed_bits: usize,
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    end: usize,
}

impl<'a> Bits<'a> {
    fn get(&mut self, n: usize) -> DecodeResult<u32> {
        if self.end - self.pos < n {
            return Err(DecodeError::Invalid(
                "AAC SBR extension data truncated".into(),
            ));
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

fn parse_header(bits: &mut Bits) -> DecodeResult<SbrHeader> {
    let amp_res = bits.flag()?;
    let start_freq = bits.get(4)? as u8;
    let stop_freq = bits.get(4)? as u8;
    let xover_band = bits.get(3)? as u8;
    let _reserved = bits.get(2)?;
    let header_extra_1 = bits.flag()?;
    let header_extra_2 = bits.flag()?;
    let (freq_scale, alter_scale, noise_bands) = if header_extra_1 {
        (bits.get(2)? as u8, bits.flag()?, bits.get(2)? as u8)
    } else {
        (2, true, 2)
    };
    let (limiter_bands, limiter_gains, interpol_freq, smoothing_mode) = if header_extra_2 {
        (
            bits.get(2)? as u8,
            bits.get(2)? as u8,
            bits.flag()?,
            bits.flag()?,
        )
    } else {
        (2, 2, true, true)
    };
    Ok(SbrHeader {
        amp_res,
        start_freq,
        stop_freq,
        xover_band,
        header_extra_1,
        header_extra_2,
        freq_scale,
        alter_scale,
        noise_bands,
        limiter_bands,
        limiter_gains,
        interpol_freq,
        smoothing_mode,
    })
}

/// Pointer field width: ceil(log2(num_env + 1)).
fn pointer_bits(num_env: usize) -> usize {
    let mut bits = 0;
    while (1usize << bits) < num_env + 1 {
        bits += 1;
    }
    bits
}

fn parse_grid(bits: &mut Bits) -> DecodeResult<SbrChannelGrid> {
    let frame_class = SbrFrameClass::from_bits(bits.get(2)? as u8);
    let mut var_bord_0 = None;
    let mut var_bord_1 = None;
    let mut rel_bord_0 = Vec::new();
    let mut rel_bord_1 = Vec::new();
    let mut pointer = None;
    let (num_env, freq_res) = match frame_class {
        SbrFrameClass::FixFix => {
            let tmp = bits.get(2)?;
            if tmp == 3 {
                return Err(DecodeError::Invalid(
                    "AAC SBR FIXFIX envelope count 8 is reserved".into(),
                ));
            }
            let num_env = 1usize << tmp;
            let res = bits.flag()?;
            (num_env, vec![res; num_env])
        }
        SbrFrameClass::FixVar => {
            var_bord_1 = Some(bits.get(2)? as u8);
            let num_rel_1 = bits.get(2)? as usize;
            let num_env = num_rel_1 + 1;
            for _ in 0..num_rel_1 {
                rel_bord_1.push(bits.get(2)? as u8);
            }
            pointer = Some(bits.get(pointer_bits(num_env))? as u8);
            // Transmitted in reverse envelope order.
            let mut freq_res = vec![false; num_env];
            for env in (0..num_env).rev() {
                freq_res[env] = bits.flag()?;
            }
            (num_env, freq_res)
        }
        SbrFrameClass::VarFix => {
            var_bord_0 = Some(bits.get(2)? as u8);
            let num_rel_0 = bits.get(2)? as usize;
            let num_env = num_rel_0 + 1;
            for _ in 0..num_rel_0 {
                rel_bord_0.push(bits.get(2)? as u8);
            }
            pointer = Some(bits.get(pointer_bits(num_env))? as u8);
            let mut freq_res = Vec::with_capacity(num_env);
            for _ in 0..num_env {
                freq_res.push(bits.flag()?);
            }
            (num_env, freq_res)
        }
        SbrFrameClass::VarVar => {
            var_bord_0 = Some(bits.get(2)? as u8);
            var_bord_1 = Some(bits.get(2)? as u8);
            let num_rel_0 = bits.get(2)? as usize;
            let num_rel_1 = bits.get(2)? as usize;
            let num_env = num_rel_0 + num_rel_1 + 1;
            for _ in 0..num_rel_0 {
                rel_bord_0.push(bits.get(2)? as u8);
            }
            for _ in 0..num_rel_1 {
                rel_bord_1.push(bits.get(2)? as u8);
            }
            pointer = Some(bits.get(pointer_bits(num_env))? as u8);
            let mut freq_res = Vec::with_capacity(num_env);
            for _ in 0..num_env {
                freq_res.push(bits.flag()?);
            }
            (num_env, freq_res)
        }
    };
    if let Some(p) = pointer {
        if p as usize > num_env {
            return Err(DecodeError::Invalid(format!(
                "AAC SBR transient pointer {p} exceeds {num_env} envelopes"
            )));
        }
    }
    Ok(SbrChannelGrid {
        frame_class,
        num_env,
        num_noise: if num_env > 1 { 2 } else { 1 },
        var_bord_0,
        var_bord_1,
        rel_bord_0,
        rel_bord_1,
        pointer,
        freq_res,
        df_env: Vec::new(),
        df_noise: Vec::new(),
    })
}

fn parse_dtdf(bits: &mut Bits, grid: &mut SbrChannelGrid) -> DecodeResult<()> {
    for _ in 0..grid.num_env {
        grid.df_env.push(bits.flag()?);
    }
    for _ in 0..grid.num_noise {
        grid.df_noise.push(bits.flag()?);
    }
    Ok(())
}

/// Parse one `sbr_extension_data` payload (the bits after the
/// 4-bit extension type in a `fill_element`) located at
/// `start_bit` within `data`, spanning `bit_len` bits.
/// `id_aac` is the preceding channel element id (0 = SCE,
/// 1 = CPE); `crc` selects the `EXT_SBR_DATA_CRC` form.
pub fn parse_sbr_extension_data(
    data: &[u8],
    start_bit: usize,
    bit_len: usize,
    id_aac: u8,
    crc: bool,
) -> DecodeResult<SbrExtension> {
    if start_bit + bit_len > data.len() * 8 {
        return Err(DecodeError::Invalid(
            "AAC SBR extension data out of bounds".into(),
        ));
    }
    let mut bits = Bits {
        data,
        pos: start_bit,
        end: start_bit + bit_len,
    };
    let crc_bits = if crc {
        Some(bits.get(10)? as u16)
    } else {
        None
    };
    let header = if bits.flag()? {
        Some(parse_header(&mut bits)?)
    } else {
        None
    };
    let (coupling, mut channels) = match id_aac {
        0 => {
            if bits.flag()? {
                bits.get(4)?; // bs_reserved
            }
            let mut grid = parse_grid(&mut bits)?;
            parse_dtdf(&mut bits, &mut grid)?;
            (None, vec![grid])
        }
        1 => {
            if bits.flag()? {
                bits.get(4)?;
                bits.get(4)?;
            }
            let coupling = bits.flag()?;
            let grid0 = parse_grid(&mut bits)?;
            let grid1 = if coupling {
                grid0.clone()
            } else {
                parse_grid(&mut bits)?
            };
            let mut channels = vec![grid0, grid1];
            parse_dtdf(&mut bits, &mut channels[0])?;
            parse_dtdf(&mut bits, &mut channels[1])?;
            (Some(coupling), channels)
        }
        _ => {
            return Err(DecodeError::Invalid(format!(
                "AAC SBR data for element id {id_aac} is not SCE/CPE"
            )))
        }
    };
    let bits_consumed = bits.pos - start_bit;
    Ok(SbrExtension {
        crc_present: crc,
        crc_bits,
        header,
        coupling,
        channels: std::mem::take(&mut channels),
        bits_consumed,
        unparsed_bits: bit_len - bits_consumed,
    })
}

/// SBR output sample rates with normative start/stop tables
/// (dual-rate HE-AAC: twice the AAC core rate).
pub const SBR_SAMPLE_RATES: [u32; 9] = [
    16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000,
];

/// Derived SBR frequency-band tables for one header at one
/// output sample rate. All entries are QMF subband indices
/// (0..=64); each table holds `bands + 1` borders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbrBandTables {
    /// SBR output sample rate the tables were derived for.
    pub sample_rate: u32,
    /// Lower SBR border (start QMF band).
    pub k0: u8,
    /// Upper SBR border (stop QMF band).
    pub k2: u8,
    /// Crossover band: `master[xover_band]`, where envelope
    /// coding starts. At most 32 in dual-rate operation.
    pub kx: u8,
    /// Master frequency-band borders, `k0..=k2` inclusive.
    pub master: Vec<u8>,
    /// High-resolution envelope borders (`master` from the
    /// crossover on); `len() - 1` is the high band count an
    /// envelope with `freq_res = 1` carries.
    pub high: Vec<u8>,
    /// Low-resolution envelope borders (every second high
    /// border, always ending at `k2`); `len() - 1` is the
    /// low band count.
    pub low: Vec<u8>,
    /// Noise-floor band count (`N_Q`, 1..=5). The noise
    /// border table itself lands with envelope decoding.
    pub num_noise_bands: usize,
}

impl SbrBandTables {
    pub fn num_master_bands(&self) -> usize {
        self.master.len() - 1
    }
    pub fn num_high_bands(&self) -> usize {
        self.high.len() - 1
    }
    pub fn num_low_bands(&self) -> usize {
        self.low.len() - 1
    }
}

/// (k0_min, start offsets, stop table, max k2-k0 span) for
/// one SBR output rate; normative ISO/IEC 14496-3 tables.
/// The stop table lists the 14 candidate stop bands whose
/// successive differences, sorted ascending, accumulate
/// from the first entry by `bs_stop_freq` steps.
fn rate_tables(sample_rate: u32) -> Option<(i32, [i32; 16], [i32; 14], i32)> {
    Some(match sample_rate {
        16000 => (
            24,
            [-8, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7],
            [48, 49, 50, 51, 52, 54, 55, 56, 57, 59, 60, 61, 63, 64],
            48,
        ),
        22050 => (
            17,
            [-5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13],
            [35, 37, 38, 40, 42, 44, 46, 48, 51, 53, 56, 58, 61, 64],
            48,
        ),
        24000 => (
            16,
            [-5, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16],
            [32, 34, 36, 38, 40, 42, 44, 46, 49, 52, 55, 58, 61, 64],
            48,
        ),
        32000 => (
            16,
            [-6, -4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16],
            [32, 34, 36, 38, 40, 42, 44, 46, 49, 52, 55, 58, 61, 64],
            48,
        ),
        44100 => (
            12,
            [-4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20],
            [23, 25, 27, 29, 32, 34, 37, 40, 43, 47, 51, 55, 59, 64],
            35,
        ),
        48000 => (
            11,
            [-4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20],
            [21, 23, 25, 27, 30, 32, 35, 38, 42, 45, 49, 54, 59, 64],
            32,
        ),
        64000 => (
            10,
            [-4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20],
            [20, 22, 24, 26, 29, 31, 34, 37, 41, 45, 49, 54, 59, 64],
            32,
        ),
        88200 => (
            7,
            [-2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20, 24],
            [15, 17, 19, 21, 23, 26, 29, 33, 37, 41, 46, 51, 57, 64],
            32,
        ),
        96000 => (
            7,
            [-2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20, 24],
            [13, 15, 17, 19, 21, 24, 27, 31, 35, 39, 44, 50, 57, 64],
            32,
        ),
        _ => return None,
    })
}

fn round_half_up(x: f64) -> i32 {
    (x + 0.5).floor() as i32
}

/// Log-spaced band widths between `start` and `stop`:
/// geometric borders rounded to QMF bands, widths sorted
/// ascending so widths never shrink with frequency.
fn log_band_widths(start: i32, stop: i32, num_bands: usize) -> Vec<i32> {
    let mut widths = Vec::with_capacity(num_bands);
    let mut previous = start;
    for i in 1..=num_bands {
        let border = round_half_up(
            start as f64 * (stop as f64 / start as f64).powf(i as f64 / num_bands as f64),
        );
        widths.push(border - previous);
        previous = border;
    }
    widths.sort_unstable();
    widths
}

fn borders_from_widths(start: i32, widths: &[i32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(widths.len() + 1);
    let mut at = start;
    out.push(at as u8);
    for &w in widths {
        at += w;
        out.push(at as u8);
    }
    out
}

impl SbrHeader {
    /// Derive the master/high/low frequency-band tables for
    /// this header at the given SBR output sample rate
    /// (dual-rate HE-AAC; the rate is twice the AAC core
    /// rate). Refuses, by name, rates without normative
    /// tables and header combinations no conforming encoder
    /// may emit.
    pub fn band_tables(&self, sample_rate: u32) -> DecodeResult<SbrBandTables> {
        let (k0_min, offsets, stop_table, max_span) =
            rate_tables(sample_rate).ok_or_else(|| {
                DecodeError::Invalid(format!(
                    "AAC SBR sample rate {sample_rate} has no master band table"
                ))
            })?;
        if self.start_freq > 15 || self.stop_freq > 15 || self.freq_scale > 3 {
            return Err(DecodeError::Invalid(
                "AAC SBR header field out of range for band derivation".into(),
            ));
        }
        let k0 = k0_min + offsets[self.start_freq as usize];
        let k2 = match self.stop_freq {
            14 => (2 * k0).min(64),
            15 => (3 * k0).min(64),
            stop => {
                let mut diffs: Vec<i32> = stop_table.windows(2).map(|w| w[1] - w[0]).collect();
                diffs.sort_unstable();
                (stop_table[0] + diffs[..stop as usize].iter().sum::<i32>()).min(64)
            }
        };
        if k0 < 1 || k2 <= k0 {
            return Err(DecodeError::Invalid(format!(
                "AAC SBR band range {k0}..{k2} is empty at {sample_rate} Hz"
            )));
        }
        if k2 - k0 > max_span {
            return Err(DecodeError::Invalid(format!(
                "AAC SBR band span {} exceeds {max_span} at {sample_rate} Hz",
                k2 - k0
            )));
        }

        let master: Vec<u8> = if self.freq_scale == 0 {
            // Linear scale: alter_scale 0 -> width 1 bands,
            // 1 -> width 2; the count is even and the residual
            // is absorbed one band at a time: overshoot
            // narrows bands from the low end, undershoot
            // widens bands from the high end.
            let dk: i32 = if self.alter_scale { 2 } else { 1 };
            let num_bands = if self.alter_scale {
                2 * (((k2 - k0) / dk + 1) / 2)
            } else {
                2 * ((k2 - k0) / 2)
            };
            if num_bands < 1 {
                return Err(DecodeError::Invalid(
                    "AAC SBR linear band table has no bands".into(),
                ));
            }
            let mut widths = vec![dk; num_bands as usize];
            let mut diff = k2 - (k0 + num_bands * dk);
            if diff < 0 {
                let mut i = 0;
                while diff != 0 {
                    widths[i] -= 1;
                    i += 1;
                    diff += 1;
                }
            } else if diff > 0 {
                let mut i = widths.len() - 1;
                while diff != 0 {
                    widths[i] += 1;
                    i = i.wrapping_sub(1);
                    diff -= 1;
                }
            }
            if widths.iter().any(|&w| w < 1) {
                return Err(DecodeError::Invalid(
                    "AAC SBR linear band table has a zero-width band".into(),
                ));
            }
            borders_from_widths(k0, &widths)
        } else {
            // Log scale: 12/10/8 bands per octave. Above
            // k2/k0 > 2.2449 the table splits at k1 = 2*k0;
            // the upper region is warped by 1.3 when
            // alter_scale is set (fewer, wider bands).
            let half_bpo = [6.0f64, 5.0, 4.0][(self.freq_scale - 1) as usize];
            let bands = |a: i32, b: i32, warp: f64| -> usize {
                (2 * round_half_up(half_bpo * (b as f64 / a as f64).log2() / warp)) as usize
            };
            let widths = if (k2 as f64 / k0 as f64) > 2.2449 {
                let k1 = 2 * k0;
                let num0 = bands(k0, k1, 1.0);
                let num1 = bands(k1, k2, if self.alter_scale { 1.3 } else { 1.0 });
                if num0 < 1 || num1 < 1 {
                    return Err(DecodeError::Invalid(
                        "AAC SBR log band table has an empty region".into(),
                    ));
                }
                let widths0 = log_band_widths(k0, k1, num0);
                let mut widths1 = log_band_widths(k1, k2, num1);
                // The first upper width may not be narrower
                // than the last lower width: shift width from
                // the widest upper band, limited so it stays
                // at least as wide as the narrowest.
                if widths0[num0 - 1] > widths1[0] {
                    let mut change = widths0[num0 - 1] - widths1[0];
                    change = change.min((widths1[num1 - 1] - widths1[0]) / 2);
                    widths1[0] += change;
                    widths1[num1 - 1] -= change;
                    widths1.sort_unstable();
                }
                [widths0, widths1].concat()
            } else {
                let num = bands(k0, k2, 1.0);
                if num < 1 {
                    return Err(DecodeError::Invalid(
                        "AAC SBR log band table has no bands".into(),
                    ));
                }
                log_band_widths(k0, k2, num)
            };
            if widths.iter().any(|&w| w < 1) {
                return Err(DecodeError::Invalid(format!(
                    "AAC SBR log band table has a zero-width band \
                     (k0 {k0} too low for freq_scale {})",
                    self.freq_scale
                )));
            }
            borders_from_widths(k0, &widths)
        };
        debug_assert_eq!(master.first(), Some(&(k0 as u8)));
        debug_assert_eq!(master.last(), Some(&(k2 as u8)));

        let xover = self.xover_band as usize;
        if xover >= master.len() - 1 {
            return Err(DecodeError::Invalid(format!(
                "AAC SBR xover_band {xover} leaves no envelope bands \
                 in a {}-band master table",
                master.len() - 1
            )));
        }
        let kx = master[xover];
        if kx > 32 {
            return Err(DecodeError::Invalid(format!(
                "AAC SBR crossover band {kx} exceeds 32 in dual-rate operation"
            )));
        }
        let high: Vec<u8> = master[xover..].to_vec();
        let num_low = (high.len() - 1).div_ceil(2);
        let mut low: Vec<u8> = (0..num_low).map(|i| high[2 * i]).collect();
        low.push(k2 as u8);

        let num_noise_bands = if self.noise_bands == 0 {
            1
        } else {
            let n = round_half_up(self.noise_bands as f64 * (k2 as f64 / kx as f64).log2());
            if n > 5 {
                return Err(DecodeError::Invalid(format!(
                    "AAC SBR noise band count {n} exceeds 5"
                )));
            }
            (n.max(1)) as usize
        };

        Ok(SbrBandTables {
            sample_rate,
            k0: k0 as u8,
            k2: k2 as u8,
            kx,
            master,
            high,
            low,
            num_noise_bands,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic spec-syntax writer (no HE-AAC encoder on the
    /// VM; see module docs).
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
        fn header(&mut self, extra1: bool, extra2: bool) {
            self.flag(true); // header_flag
            self.flag(true); // amp_res
            self.put(5, 4); // start_freq
            self.put(9, 4); // stop_freq
            self.put(1, 3); // xover_band
            self.put(0, 2); // reserved
            self.flag(extra1);
            self.flag(extra2);
            if extra1 {
                self.put(3, 2); // freq_scale
                self.flag(false); // alter_scale
                self.put(1, 2); // noise_bands
            }
            if extra2 {
                self.put(1, 2); // limiter_bands
                self.put(0, 2); // limiter_gains
                self.flag(false); // interpol_freq
                self.flag(false); // smoothing_mode
            }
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
    }

    #[test]
    fn mono_fixfix_with_header_extras() {
        let mut w = Writer::default();
        w.header(true, true);
        w.flag(false); // bs_data_extra
        w.put(0, 2); // FIXFIX
        w.put(1, 2); // num_env = 2
        w.flag(true); // freq_res high
        w.flag(true); // df_env[0]
        w.flag(false); // df_env[1]
        w.flag(false); // df_noise[0]
        w.flag(true); // df_noise[1]
                      // Trailing unparsed envelope-ish bits.
        w.put(0xAB, 8);
        let data = w.bytes();
        let sbr = parse_sbr_extension_data(&data, 0, w.bits.len(), 0, false).unwrap();
        assert!(!sbr.crc_present);
        let h = sbr.header.unwrap();
        assert!(h.amp_res);
        assert_eq!((h.start_freq, h.stop_freq, h.xover_band), (5, 9, 1));
        assert_eq!((h.freq_scale, h.alter_scale, h.noise_bands), (3, false, 1));
        assert_eq!(
            (
                h.limiter_bands,
                h.limiter_gains,
                h.interpol_freq,
                h.smoothing_mode
            ),
            (1, 0, false, false)
        );
        assert_eq!(sbr.coupling, None);
        let ch = &sbr.channels[0];
        assert_eq!(ch.frame_class, SbrFrameClass::FixFix);
        assert_eq!((ch.num_env, ch.num_noise), (2, 2));
        assert_eq!(ch.freq_res, vec![true, true]);
        assert_eq!(ch.df_env, vec![true, false]);
        assert_eq!(ch.df_noise, vec![false, true]);
        assert_eq!(sbr.unparsed_bits, 8);
        assert_eq!(sbr.bits_consumed + 8, w.bits.len());
    }

    #[test]
    fn header_defaults_and_no_header_crc() {
        // Header without extras: spec defaults apply.
        let mut w = Writer::default();
        w.header(false, false);
        w.flag(true); // bs_data_extra
        w.put(0, 4); // reserved
        w.put(0, 2); // FIXFIX
        w.put(0, 2); // num_env = 1
        w.flag(false); // freq_res low
        w.flag(false); // df_env[0]
        w.flag(true); // df_noise[0] (single noise envelope)
        let sbr = parse_sbr_extension_data(&w.bytes(), 0, w.bits.len(), 0, false).unwrap();
        let h = sbr.header.unwrap();
        assert_eq!((h.freq_scale, h.alter_scale, h.noise_bands), (2, true, 2));
        assert_eq!(
            (
                h.limiter_bands,
                h.limiter_gains,
                h.interpol_freq,
                h.smoothing_mode
            ),
            (2, 2, true, true)
        );
        assert_eq!(sbr.channels[0].num_noise, 1);

        // CRC form, no header in this payload.
        let mut w = Writer::default();
        w.put(0x2A5, 10); // crc bits
        w.flag(false); // header_flag
        w.flag(false); // data_extra
        w.put(0, 2);
        w.put(2, 2); // num_env = 4
        w.flag(true);
        for _ in 0..4 {
            w.flag(true);
        }
        for _ in 0..2 {
            w.flag(false);
        }
        let sbr = parse_sbr_extension_data(&w.bytes(), 0, w.bits.len(), 0, true).unwrap();
        assert!(sbr.crc_present);
        assert_eq!(sbr.crc_bits, Some(0x2A5));
        assert!(sbr.header.is_none());
        assert_eq!(sbr.channels[0].num_env, 4);
        assert_eq!(sbr.unparsed_bits, 0);
    }

    #[test]
    fn stereo_coupled_fixvar_and_uncoupled_varvar() {
        // Coupled CPE, FIXVAR grid shared, separate dtdf.
        let mut w = Writer::default();
        w.header(false, false);
        w.flag(false); // data_extra
        w.flag(true); // coupling
        w.put(1, 2); // FIXVAR
        w.put(2, 2); // var_bord_1
        w.put(2, 2); // num_rel_1 -> num_env 3
        w.put(1, 2); // rel_bord_1[0]
        w.put(0, 2); // rel_bord_1[1]
        w.put(2, 2); // pointer (2 bits for 3 env)
                     // freq_res transmitted reversed: env2, env1, env0.
        w.flag(true);
        w.flag(false);
        w.flag(true);
        // dtdf ch0: 3 env + 2 noise; ch1 likewise.
        for b in [true, true, false, false, true] {
            w.flag(b);
        }
        for b in [false, false, true, true, false] {
            w.flag(b);
        }
        let sbr = parse_sbr_extension_data(&w.bytes(), 0, w.bits.len(), 1, false).unwrap();
        assert_eq!(sbr.coupling, Some(true));
        assert_eq!(sbr.channels.len(), 2);
        let (a, b) = (&sbr.channels[0], &sbr.channels[1]);
        assert_eq!(a.frame_class, SbrFrameClass::FixVar);
        assert_eq!(a.var_bord_1, Some(2));
        assert_eq!(a.rel_bord_1, vec![1, 0]);
        assert_eq!(a.pointer, Some(2));
        assert_eq!(a.freq_res, vec![true, false, true]);
        assert_eq!(b.freq_res, a.freq_res);
        assert_eq!(a.df_env, vec![true, true, false]);
        assert_eq!(b.df_env, vec![false, false, true]);
        assert_eq!(b.df_noise, vec![true, false]);

        // Uncoupled CPE: VARVAR + VARFIX grids.
        let mut w = Writer::default();
        w.flag(false); // no header
        w.flag(true); // data_extra
        w.put(0, 4);
        w.put(0, 4);
        w.flag(false); // coupling
        w.put(3, 2); // VARVAR
        w.put(1, 2); // var_bord_0
        w.put(3, 2); // var_bord_1
        w.put(2, 2); // num_rel_0
        w.put(2, 2); // num_rel_1 -> num_env 5
        for v in [0u32, 1, 2, 3] {
            w.put(v, 2);
        }
        w.put(5, 3); // pointer (3 bits for 5 env)
        for b in [true, false, true, false, true] {
            w.flag(b);
        }
        w.put(2, 2); // VARFIX
        w.put(0, 2); // var_bord_0
        w.put(0, 2); // num_rel_0 -> num_env 1
        w.put(0, 1); // pointer (1 bit for 1 env)
        w.flag(false); // freq_res
                       // dtdf ch0 5+2, ch1 1+1
        for _ in 0..7 {
            w.flag(true);
        }
        for _ in 0..2 {
            w.flag(false);
        }
        let sbr = parse_sbr_extension_data(&w.bytes(), 0, w.bits.len(), 1, false).unwrap();
        assert_eq!(sbr.coupling, Some(false));
        assert_eq!(sbr.channels[0].frame_class, SbrFrameClass::VarVar);
        assert_eq!(sbr.channels[0].num_env, 5);
        assert_eq!(sbr.channels[0].rel_bord_0, vec![0, 1]);
        assert_eq!(sbr.channels[0].rel_bord_1, vec![2, 3]);
        assert_eq!(sbr.channels[0].pointer, Some(5));
        assert_eq!(sbr.channels[1].frame_class, SbrFrameClass::VarFix);
        assert_eq!(sbr.channels[1].num_env, 1);
        assert_eq!(sbr.channels[1].num_noise, 1);
        assert_eq!(sbr.unparsed_bits, 0);
    }

    #[test]
    fn malformed_sbr_errors_without_panic() {
        // FIXFIX reserved count, pointer out of range, bad
        // element id, out-of-bounds slice.
        let mut w = Writer::default();
        w.flag(false);
        w.flag(false);
        w.put(0, 2);
        w.put(3, 2); // reserved num_env 8
        assert!(parse_sbr_extension_data(&w.bytes(), 0, w.bits.len(), 0, false).is_err());

        let mut w = Writer::default();
        w.flag(false);
        w.flag(false);
        w.put(2, 2); // VARFIX
        w.put(0, 2);
        w.put(0, 2); // num_env 1
        w.put(1, 1); // pointer 1 is allowed (= num_env)
        w.flag(true);
        w.flag(true);
        w.flag(true);
        assert!(parse_sbr_extension_data(&w.bytes(), 0, w.bits.len(), 0, false).is_ok());

        assert!(parse_sbr_extension_data(&[0xFF], 0, 8, 3, false).is_err());
        assert!(parse_sbr_extension_data(&[0xFF], 4, 8, 0, false).is_err());

        // Every truncation of a valid payload errors or
        // parses; never panics. Random garbage likewise.
        let mut w = Writer::default();
        w.header(true, true);
        w.flag(false);
        w.flag(true);
        w.put(1, 2);
        w.put(1, 2);
        w.put(1, 2);
        w.put(0, 2);
        w.put(1, 2);
        for _ in 0..3 {
            w.flag(true);
        }
        for _ in 0..10 {
            w.flag(false);
        }
        let data = w.bytes();
        for cut in 0..w.bits.len() {
            let _ = parse_sbr_extension_data(&data, 0, cut, 1, false);
        }
        let mut state = 0x1234_5678u32;
        for _ in 0..200 {
            let len = (state >> 16) as usize % 48;
            let data: Vec<u8> = (0..len)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                })
                .collect();
            let _ = parse_sbr_extension_data(&data, 0, len * 8, 1, true);
            let _ = parse_sbr_extension_data(&data, 0, len * 8, 0, false);
        }
    }

    fn header(
        start_freq: u8,
        stop_freq: u8,
        xover_band: u8,
        freq_scale: u8,
        alter_scale: bool,
        noise_bands: u8,
    ) -> SbrHeader {
        SbrHeader {
            amp_res: true,
            start_freq,
            stop_freq,
            xover_band,
            header_extra_1: true,
            header_extra_2: false,
            freq_scale,
            alter_scale,
            noise_bands,
            limiter_bands: 2,
            limiter_gains: 2,
            interpol_freq: true,
            smoothing_mode: true,
        }
    }

    #[test]
    fn band_tables_two_region_log_48k() {
        // 48 kHz, start 5 -> k0 13, stop 9 -> k2 45 (sorted
        // stop diffs), freq_scale 2 (10 bands/octave),
        // alter_scale warp on the upper region.
        let t = header(5, 9, 1, 2, true, 2).band_tables(48000).unwrap();
        assert_eq!((t.k0, t.k2, t.kx), (13, 45, 14));
        assert_eq!(
            t.master,
            vec![13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 26, 28, 31, 34, 37, 41, 45]
        );
        assert_eq!(t.num_master_bands(), 16);
        assert_eq!(t.high, t.master[1..].to_vec());
        assert_eq!(t.num_high_bands(), 15);
        assert_eq!(t.low, vec![14, 16, 18, 20, 24, 28, 34, 41, 45]);
        assert_eq!(t.num_low_bands(), 8);
        assert_eq!(t.num_noise_bands, 3);

        // Without alter_scale the upper region is unwarped
        // and carries more, narrower bands.
        let t = header(5, 9, 0, 2, false, 0).band_tables(48000).unwrap();
        assert_eq!(
            t.master,
            vec![13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 26, 28, 30, 32, 34, 36, 39, 42, 45]
        );
        assert_eq!(t.num_noise_bands, 1); // noise_bands 0 -> 1
    }

    #[test]
    fn band_tables_one_region_and_linear() {
        // One log region (k2/k0 = 2): 48 kHz start 8 -> 16,
        // stop 5 -> 32, freq_scale 3 (8 bands/octave).
        let t = header(8, 5, 0, 3, true, 2).band_tables(48000).unwrap();
        assert_eq!(t.master, vec![16, 17, 19, 21, 23, 25, 27, 29, 32]);

        // Linear freq_scale 0 at 44.1 kHz: k0 8, k2 23.
        // alter_scale 0: width-1 bands, undershoot widens
        // the last band.
        let t = header(0, 0, 0, 0, false, 0).band_tables(44100).unwrap();
        assert_eq!(
            t.master,
            vec![8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 23]
        );
        // alter_scale 1: width-2 bands, overshoot narrows
        // the first band.
        let t = header(0, 0, 0, 0, true, 0).band_tables(44100).unwrap();
        assert_eq!(t.master, vec![8, 9, 11, 13, 15, 17, 19, 21, 23]);
    }

    #[test]
    fn band_tables_stop_freq_14_15_and_parsed_header() {
        // stop_freq 14/15 are multiples of k0, not table rows.
        let t = header(5, 14, 0, 2, true, 2).band_tables(48000).unwrap();
        assert_eq!((t.k0, t.k2), (13, 26));
        let t = header(5, 15, 0, 2, true, 2).band_tables(48000).unwrap();
        assert_eq!((t.k0, t.k2), (13, 39));

        // A header parsed from a payload (defaults: freq
        // scale 2, alter on, noise bands 2) derives the
        // same table as the equivalent constructed header.
        let mut w = Writer::default();
        w.header(false, false); // start 5, stop 9, xover 1
        w.flag(false);
        w.put(0, 2);
        w.put(0, 2);
        w.flag(true);
        w.flag(true);
        w.flag(true);
        let sbr = parse_sbr_extension_data(&w.bytes(), 0, w.bits.len(), 0, false).unwrap();
        let t = sbr.header.unwrap().band_tables(48000).unwrap();
        assert_eq!((t.k0, t.k2, t.kx, t.num_master_bands()), (13, 45, 14, 16));
    }

    #[test]
    fn band_tables_refuse_invalid_combinations() {
        // Rate without normative tables.
        assert!(header(5, 9, 0, 2, true, 2).band_tables(12345).is_err());
        // Empty range: 96 kHz start 15 -> k0 31, stop 0 -> 13.
        assert!(header(15, 0, 0, 2, true, 2).band_tables(96000).is_err());
        // Span over the 48 kHz limit of 32.
        assert!(header(0, 13, 0, 2, true, 2).band_tables(48000).is_err());
        // Zero-width log bands: k0 7 at freq_scale 1.
        assert!(header(0, 5, 0, 1, true, 2).band_tables(48000).is_err());
        // xover_band past the master table (6 bands, xover 7).
        assert!(header(11, 6, 7, 3, true, 2).band_tables(48000).is_err());
        // Crossover above QMF band 32 (16 kHz, xover 5 -> 34).
        assert!(header(8, 0, 5, 2, true, 2).band_tables(16000).is_err());
        // Noise band count over 5.
        assert!(header(4, 9, 0, 2, true, 3).band_tables(48000).is_err());
    }

    #[test]
    fn band_tables_invariants_over_all_headers() {
        let mut ok = 0usize;
        for &rate in &SBR_SAMPLE_RATES {
            // k2 is non-decreasing in stop_freq 0..=13.
            let mut last_k2 = 0u8;
            for stop in 0..=13u8 {
                if let Ok(t) = header(4, stop, 0, 3, true, 0).band_tables(rate) {
                    assert!(t.k2 >= last_k2, "rate {rate} stop {stop}");
                    last_k2 = t.k2;
                }
            }
            for start in 0..=15u8 {
                for stop in 0..=15u8 {
                    for freq_scale in 0..=3u8 {
                        for alter in [false, true] {
                            let h = header(start, stop, 0, freq_scale, alter, 0);
                            if let Ok(t) = h.band_tables(rate) {
                                ok += 1;
                                assert_eq!(t.master.first(), Some(&t.k0));
                                assert_eq!(t.master.last(), Some(&t.k2));
                                assert!(t.kx <= 32 && t.k2 <= 64);
                                assert!(
                                    t.master.windows(2).all(|w| w[1] > w[0]),
                                    "non-increasing master {t:?}"
                                );
                                assert_eq!(t.high.first(), Some(&t.kx));
                                assert_eq!(t.low.first(), Some(&t.kx));
                                assert_eq!(t.low.last(), Some(&t.k2));
                                assert_eq!(t.num_low_bands(), t.num_high_bands().div_ceil(2));
                                assert!((1..=5).contains(&t.num_noise_bands));
                            }
                        }
                    }
                }
            }
        }
        // Most of the header space is derivable; the rest is
        // refused above rather than silently tabled.
        assert!(ok > 4000, "only {ok} derivable headers");
    }
}
