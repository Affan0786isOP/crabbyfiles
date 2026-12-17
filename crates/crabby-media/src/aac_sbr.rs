//! HE-AAC Spectral Band Replication, stages 1–2: parsing
//! and envelope decoding of the `sbr_extension_data`
//! payload carried in AAC `fill_element`s (extension types
//! `EXT_SBR_DATA` = 13 and `EXT_SBR_DATA_CRC` = 14,
//! ISO/IEC 14496-3 §4.6.18).
//!
//! Stage 1 ([`parse_sbr_extension_data`]): the optional
//! 10-bit CRC field (located, not verified), the
//! `bs_header_flag` / `sbr_header` fields with the spec
//! defaults for the extra-1/extra-2 groups, and for single
//! and channel-pair elements the `bs_data_extra` reserved
//! bits, coupling flag, the full `sbr_grid` syntax for all
//! four frame classes (FIXFIX/FIXVAR/VARFIX/VARVAR: variable
//! borders, relative borders, transient pointer, per-envelope
//! frequency resolution) and `sbr_dtdf` (envelope/noise
//! delta-coding flags: `bs_df_env`/`bs_df_noise` 0 = delta
//! in frequency, 1 = delta in time). Envelope counts are
//! validated against the class limits (FIXFIX 1/2/4, VARVAR
//! at most 5).
//!
//! Stage 2 ([`derive_sbr_band_tables`] +
//! [`decode_sbr_extension_data`]): master frequency band
//! table derivation from the header (`bs_start_freq` /
//! `bs_stop_freq` → k0/k2, `bs_freq_scale` /
//! `bs_alter_scale` → the log-spaced or linear master
//! table, `bs_xover_band` → high/low tables,
//! `bs_noise_bands` → noise table; `bs_stop_freq` 14/15
//! mean 2*k0/3*k0 capped at 64, and invalid combinations —
//! empty k0..k2 range, span over the per-rate limit,
//! crossover past the master table or above QMF band 32,
//! zero-width bands, noise count out of 1..=5 — are refused
//! by name instead of producing a table), then the rest of the
//! payload syntax: inverse-filtering modes, envelope and
//! noise-floor Huffman decoding (frequency- and
//! time-delta, 1.5 dB and 3 dB books, coupled-pair
//! balance books; noise frequency deltas use the 3 dB
//! envelope books, per spec) into raw quantized
//! scalefactors, sinusoidal-coding flags, and the
//! `sbr_extension` container size/id. Time-delta decoding
//! takes the previous frame's last envelope/noise values
//! from the caller and applies the spec's band-count
//! remapping when frequency resolution changes.
//!
//! What is not: CRC verification, dequantization/stereo
//! unmapping of the coupled pair, the limiter band table,
//! Parametric Stereo inside the extension container, QMF
//! analysis / HF generation / adjustment. No HE-AAC PCM
//! is claimed anywhere: callers see SBR presence via
//! [`crate::aac_spectral::AacUnappliedTools::sbr`], and
//! the raw-data-block parser still uses the stage-1 parse
//! (it does not track the SBR sample rate or previous
//! envelopes needed for stage 2).
//!
//! Table provenance: the envelope/noise Huffman codebooks
//! and the start-frequency offsets below are the
//! normative ISO/IEC 14496-3 tables, required verbatim
//! for interoperability (same situation as
//! [`crate::aac_tables`]); they were transcribed from
//! published table listings and are validated
//! structurally by the tests (complete prefix codes,
//! Kraft sum exactly 1).
//!
//! Fixture provenance: no HE-AAC encoder is available on
//! the build VM (ffmpeg 8.1.2's native AAC encoder is
//! LC-only; no libfdk-aac/faac), so tests use synthetic
//! spec-syntax bitstreams built by a test writer, with
//! band-table expectations derived by hand from the spec
//! formulas in the test comments. A real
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
    /// Envelope amplitude resolution (`bs_amp_res`):
    /// false = 1.5 dB steps, true = 3 dB steps. Forced to
    /// 1.5 dB (0) for a single FIXFIX envelope regardless
    /// of this flag, per the grid syntax.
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
    /// (false = delta in frequency, true = delta in time).
    pub df_env: Vec<bool>,
    /// `bs_df_noise`: per-noise-envelope delta flags
    /// (same sense as `df_env`).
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

/// Derived SBR frequency band tables (ISO/IEC 14496-3
/// §4.6.18.3.2). All vectors hold QMF subband borders:
/// `master` has `n_master + 1` entries from k0 to k2,
/// `high`/`low` are the envelope tables after the
/// crossover band, and `noise` is the noise-floor (and
/// inverse-filtering) table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbrBandTables {
    /// SBR sample rate the tables were derived for (the
    /// output rate, twice the AAC core rate for implicit
    /// SBR).
    pub sample_rate: u32,
    /// First QMF subband of the master table.
    pub k0: u8,
    /// Stop QMF subband (exclusive) of the SBR range.
    pub k2: u8,
    /// First QMF subband of the envelope tables
    /// (`master[bs_xover_band]`).
    pub kx: u8,
    pub master: Vec<u8>,
    pub high: Vec<u8>,
    pub low: Vec<u8>,
    pub noise: Vec<u8>,
}

impl SbrBandTables {
    /// Envelope band count at the given frequency
    /// resolution (true = high).
    pub fn num_env_bands(&self, freq_res_high: bool) -> usize {
        if freq_res_high {
            self.high.len() - 1
        } else {
            self.low.len() - 1
        }
    }
    pub fn num_master_bands(&self) -> usize {
        self.master.len() - 1
    }
    pub fn num_high_bands(&self) -> usize {
        self.high.len() - 1
    }
    pub fn num_low_bands(&self) -> usize {
        self.low.len() - 1
    }
    /// Noise-floor / inverse-filtering band count (NQ).
    pub fn num_noise_bands(&self) -> usize {
        self.noise.len() - 1
    }
}

/// Normative `bs_start_freq` offsets by SBR sample-rate
/// class (16, 22.05, 24, 32, 40, 44.1–64, >64 kHz).
const START_FREQ_OFFSET: [[i8; 16]; 7] = [
    [-8, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7],
    [-5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13],
    [-5, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16],
    [-6, -4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16],
    [-1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 13, 15, 17, 19],
    [-4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20],
    [-2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20, 24],
];

/// Map an SBR sample rate to the spec's table rate and
/// offset row (sampling-frequency mapping, Table 4.68
/// ranges; rates above 96 kHz use the 96 kHz row).
fn mapped_rate(sample_rate: u32) -> (u32, usize) {
    match sample_rate {
        0..=18_782 => (16_000, 0),
        18_783..=23_003 => (22_050, 1),
        23_004..=27_712 => (24_000, 2),
        27_713..=35_776 => (32_000, 3),
        35_777..=41_999 => (40_000, 4),
        42_000..=46_008 => (44_100, 5),
        46_009..=55_425 => (48_000, 5),
        55_426..=75_131 => (64_000, 5),
        75_132..=92_016 => (88_200, 6),
        _ => (96_000, 6),
    }
}

fn nint(x: f64) -> i32 {
    (x + 0.5).floor() as i32
}

/// Log-spaced band widths for one master-table region:
/// geometric borders rounded to QMF subbands, widths
/// sorted ascending so narrow bands sit at the bottom.
fn log_region_widths(start: i32, stop: i32, half_bands: f64, warp: f64) -> DecodeResult<Vec<i32>> {
    let num_bands = 2 * nint(half_bands / warp * ((stop as f64) / (start as f64)).log2());
    if num_bands <= 0 {
        return Err(DecodeError::Invalid(
            "AAC SBR master table region has no bands".into(),
        ));
    }
    let mut widths = Vec::with_capacity(num_bands as usize);
    let mut prev = start;
    for i in 1..=num_bands {
        let cur =
            nint(start as f64 * ((stop as f64) / (start as f64)).powf(i as f64 / num_bands as f64));
        widths.push(cur - prev);
        prev = cur;
    }
    widths.sort_unstable();
    if widths.iter().any(|&w| w <= 0) {
        return Err(DecodeError::Invalid(
            "AAC SBR master table has a zero-width band".into(),
        ));
    }
    Ok(widths)
}

/// SBR output sample rates with normative start/stop tables
/// (dual-rate HE-AAC: twice the AAC core rate). Other rates
/// are mapped to the nearest table rate per the spec's
/// sampling-frequency mapping in [`derive_sbr_band_tables`].
pub const SBR_SAMPLE_RATES: [u32; 9] = [
    16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000,
];

impl SbrHeader {
    /// Derive this header's band tables at an SBR output
    /// sample rate; see [`derive_sbr_band_tables`].
    pub fn band_tables(&self, sample_rate: u32) -> DecodeResult<SbrBandTables> {
        derive_sbr_band_tables(self, sample_rate)
    }
}

/// Derive the master/high/low/noise band tables for a
/// header at the given SBR sample rate
/// (ISO/IEC 14496-3 §4.6.18.3.2).
pub fn derive_sbr_band_tables(header: &SbrHeader, sample_rate: u32) -> DecodeResult<SbrBandTables> {
    if sample_rate == 0 {
        return Err(DecodeError::Invalid("AAC SBR sample rate 0".into()));
    }
    let (fs, row) = mapped_rate(sample_rate);
    // Start/stop minima: 3/6 kHz below 32 kHz, 4/8 kHz
    // below 64 kHz, 5/10 kHz above; QMF band width is
    // fs/128, so band = NINT(hz * 128 / fs).
    let temp = if fs < 32_000 {
        3_000
    } else if fs < 64_000 {
        4_000
    } else {
        5_000
    };
    let start_min = nint(temp as f64 * 128.0 / fs as f64);
    let k0 = start_min + START_FREQ_OFFSET[row][header.start_freq as usize & 15] as i32;
    let stop_min = nint(2.0 * temp as f64 * 128.0 / fs as f64);
    let k2 = match header.stop_freq {
        14 => (2 * k0).min(64),
        15 => (3 * k0).min(64),
        stop => {
            // Geometric stop vector from stop_min to 64 in
            // 13 steps; k2 adds the `stop` narrowest steps.
            let mut dk: Vec<i32> = (0..13)
                .map(|i| {
                    let a = nint(stop_min as f64 * (64.0 / stop_min as f64).powf(i as f64 / 13.0));
                    let b = nint(
                        stop_min as f64 * (64.0 / stop_min as f64).powf((i + 1) as f64 / 13.0),
                    );
                    b - a
                })
                .collect();
            dk.sort_unstable();
            stop_min + dk[..stop as usize].iter().sum::<i32>()
        }
    };
    let k2 = k2.min(64);
    if k0 <= 0 || k2 <= k0 {
        return Err(DecodeError::Invalid(format!(
            "AAC SBR band range k0={k0} k2={k2} is empty"
        )));
    }
    let max_span = if fs <= 32_000 {
        48
    } else if fs == 44_100 {
        35
    } else {
        32
    };
    if k2 - k0 > max_span {
        return Err(DecodeError::Invalid(format!(
            "AAC SBR span {} QMF bands exceeds {max_span} at {fs} Hz",
            k2 - k0
        )));
    }

    let widths: Vec<i32> = if header.freq_scale == 0 {
        // Linear master table: uniform width dk (1, or 2
        // with alter_scale), band count rounded to even,
        // residual absorbed one band at a time from the
        // top (widening) or bottom (narrowing).
        let dk = if header.alter_scale { 2 } else { 1 };
        let span = k2 - k0;
        let num_bands = ((span + (dk & 2)) >> dk) << 1;
        if num_bands <= 0 {
            return Err(DecodeError::Invalid(
                "AAC SBR linear master table has no bands".into(),
            ));
        }
        let mut widths = vec![dk; num_bands as usize];
        let mut diff = span - num_bands * dk;
        if diff > 0 {
            let mut i = widths.len() - 1;
            while diff > 0 {
                widths[i] += 1;
                i -= 1;
                diff -= 1;
            }
        } else if diff < 0 {
            let mut i = 0;
            while diff < 0 {
                widths[i] -= 1;
                i += 1;
                diff += 1;
            }
        }
        if widths.iter().any(|&w| w <= 0) {
            return Err(DecodeError::Invalid(
                "AAC SBR linear master table has a zero-width band".into(),
            ));
        }
        widths
    } else {
        // Log-spaced: 12/10/8 bands per octave for
        // freq_scale 1/2/3. Above a k2/k0 ratio of 2.2449
        // the table splits at k1 = 2*k0 and the upper
        // region is warped by alter_scale (1.3 vs 1.0).
        let half_bands = [6.0, 5.0, 4.0][(header.freq_scale - 1) as usize];
        let two_regions = (k2 as f64) / (k0 as f64) > 2.2449;
        let k1 = if two_regions { 2 * k0 } else { k2 };
        let mut widths = log_region_widths(k0, k1, half_bands, 1.0)?;
        if two_regions {
            let warp = if header.alter_scale { 1.3 } else { 1.0 };
            let mut upper = log_region_widths(k1, k2, half_bands, warp)?;
            // Band widths must not shrink across the region
            // boundary: move width from the widest upper
            // band to the narrowest until they do not.
            let widest_lower = *widths.last().unwrap();
            if upper[0] < widest_lower {
                let change =
                    (widest_lower - upper[0]).min((upper.iter().sum::<i32>() - upper[0]) / 2);
                upper[0] += change;
                *upper.last_mut().unwrap() -= change;
                upper.sort_unstable();
                if upper.iter().any(|&w| w <= 0) {
                    return Err(DecodeError::Invalid(
                        "AAC SBR master table has a zero-width band".into(),
                    ));
                }
            }
            widths.extend(upper);
        }
        widths
    };
    if widths.len() > 48 {
        return Err(DecodeError::Invalid(format!(
            "AAC SBR master table has {} bands (max 48)",
            widths.len()
        )));
    }
    if *widths.last().unwrap() > k0 - 2 {
        return Err(DecodeError::Invalid(
            "AAC SBR widest master band exceeds k0-2".into(),
        ));
    }
    let mut master = Vec::with_capacity(widths.len() + 1);
    let mut acc = k0;
    master.push(acc as u8);
    for w in &widths {
        acc += w;
        master.push(acc as u8);
    }
    debug_assert_eq!(acc, k2);

    let xover = header.xover_band as usize;
    if xover >= widths.len() {
        return Err(DecodeError::Invalid(format!(
            "AAC SBR xover_band {xover} beyond {} master bands",
            widths.len()
        )));
    }
    let high: Vec<u8> = master[xover..].to_vec();
    let kx = high[0];
    if kx > 32 {
        return Err(DecodeError::Invalid(format!(
            "AAC SBR crossover band kx={kx} exceeds 32"
        )));
    }
    let n_high = high.len() - 1;
    let n_low = (n_high + 1) / 2;
    let mut low = Vec::with_capacity(n_low + 1);
    low.push(high[0]);
    for k in 1..=n_low {
        low.push(high[2 * k - (n_high & 1)]);
    }
    let n_q = if header.noise_bands == 0 {
        1
    } else {
        nint(header.noise_bands as f64 * ((k2 as f64) / (kx as f64)).log2())
    };
    if !(1..=5).contains(&n_q) {
        return Err(DecodeError::Invalid(format!(
            "AAC SBR noise band count {n_q} out of range"
        )));
    }
    let n_q = n_q as usize;
    let mut noise = Vec::with_capacity(n_q + 1);
    noise.push(low[0]);
    let mut temp = 0usize;
    for k in 1..=n_q {
        temp += (n_low - temp) / (n_q + 1 - k);
        noise.push(low[temp]);
    }
    Ok(SbrBandTables {
        sample_rate,
        k0: k0 as u8,
        k2: k2 as u8,
        kx,
        master,
        high,
        low,
        noise,
    })
}

/// One normative SBR Huffman codebook: entry `i` codes
/// the delta `i - lav`.
struct HuffBook {
    codes: &'static [u32],
    bits: &'static [u8],
    lav: i16,
}

const T_ENV_1_5: HuffBook = HuffBook {
    lav: 60,
    bits: &[
        18, 18, 18, 18, 18, 18, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19,
        19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 17, 18, 16, 17, 18, 17, 16, 16, 16, 16, 15, 14,
        14, 13, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 13, 14, 14,
        15, 16, 17, 16, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19,
        19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19,
        19, 19,
    ],
    codes: &[
        0x3ffd6, 0x3ffd7, 0x3ffd8, 0x3ffd9, 0x3ffda, 0x3ffdb, 0x7ffb8, 0x7ffb9, 0x7ffba, 0x7ffbb,
        0x7ffbc, 0x7ffbd, 0x7ffbe, 0x7ffbf, 0x7ffc0, 0x7ffc1, 0x7ffc2, 0x7ffc3, 0x7ffc4, 0x7ffc5,
        0x7ffc6, 0x7ffc7, 0x7ffc8, 0x7ffc9, 0x7ffca, 0x7ffcb, 0x7ffcc, 0x7ffcd, 0x7ffce, 0x7ffcf,
        0x7ffd0, 0x7ffd1, 0x7ffd2, 0x7ffd3, 0x1ffe6, 0x3ffd4, 0x0fff0, 0x1ffe9, 0x3ffd5, 0x1ffe7,
        0x0fff1, 0x0ffec, 0x0ffed, 0x0ffee, 0x07ff4, 0x03ff9, 0x03ff7, 0x01ffa, 0x01ff9, 0x00ffb,
        0x007fc, 0x003fc, 0x001fd, 0x000fd, 0x0007d, 0x0003d, 0x0001d, 0x0000d, 0x00005, 0x00001,
        0x00000, 0x00004, 0x0000c, 0x0001c, 0x0003c, 0x0007c, 0x000fc, 0x001fc, 0x003fd, 0x00ffa,
        0x01ff8, 0x03ff6, 0x03ff8, 0x07ff5, 0x0ffef, 0x1ffe8, 0x0fff2, 0x7ffd4, 0x7ffd5, 0x7ffd6,
        0x7ffd7, 0x7ffd8, 0x7ffd9, 0x7ffda, 0x7ffdb, 0x7ffdc, 0x7ffdd, 0x7ffde, 0x7ffdf, 0x7ffe0,
        0x7ffe1, 0x7ffe2, 0x7ffe3, 0x7ffe4, 0x7ffe5, 0x7ffe6, 0x7ffe7, 0x7ffe8, 0x7ffe9, 0x7ffea,
        0x7ffeb, 0x7ffec, 0x7ffed, 0x7ffee, 0x7ffef, 0x7fff0, 0x7fff1, 0x7fff2, 0x7fff3, 0x7fff4,
        0x7fff5, 0x7fff6, 0x7fff7, 0x7fff8, 0x7fff9, 0x7fffa, 0x7fffb, 0x7fffc, 0x7fffd, 0x7fffe,
        0x7ffff,
    ],
};
const F_ENV_1_5: HuffBook = HuffBook {
    lav: 60,
    bits: &[
        19, 19, 20, 20, 20, 20, 20, 20, 20, 19, 20, 20, 20, 20, 19, 20, 19, 19, 20, 18, 20, 20, 20,
        19, 20, 20, 20, 19, 20, 19, 18, 19, 18, 18, 17, 18, 17, 17, 17, 16, 16, 16, 15, 15, 14, 13,
        13, 12, 12, 11, 10, 9, 9, 8, 7, 6, 5, 4, 3, 2, 2, 3, 4, 5, 6, 8, 8, 9, 10, 11, 11, 11, 12,
        12, 13, 13, 14, 14, 16, 16, 17, 17, 18, 18, 18, 18, 18, 18, 18, 20, 19, 20, 20, 20, 20, 20,
        20, 19, 20, 20, 20, 20, 19, 20, 18, 20, 20, 19, 19, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20,
        20, 20,
    ],
    codes: &[
        0x7ffe7, 0x7ffe8, 0xfffd2, 0xfffd3, 0xfffd4, 0xfffd5, 0xfffd6, 0xfffd7, 0xfffd8, 0x7ffda,
        0xfffd9, 0xfffda, 0xfffdb, 0xfffdc, 0x7ffdb, 0xfffdd, 0x7ffdc, 0x7ffdd, 0xfffde, 0x3ffe4,
        0xfffdf, 0xfffe0, 0xfffe1, 0x7ffde, 0xfffe2, 0xfffe3, 0xfffe4, 0x7ffdf, 0xfffe5, 0x7ffe0,
        0x3ffe8, 0x7ffe1, 0x3ffe0, 0x3ffe9, 0x1ffef, 0x3ffe5, 0x1ffec, 0x1ffed, 0x1ffee, 0x0fff4,
        0x0fff3, 0x0fff0, 0x07ff7, 0x07ff6, 0x03ffa, 0x01ffa, 0x01ff9, 0x00ffa, 0x00ff8, 0x007f9,
        0x003fb, 0x001fc, 0x001fa, 0x000fb, 0x0007c, 0x0003c, 0x0001c, 0x0000c, 0x00005, 0x00001,
        0x00000, 0x00004, 0x0000d, 0x0001d, 0x0003d, 0x000fa, 0x000fc, 0x001fb, 0x003fa, 0x007f8,
        0x007fa, 0x007fb, 0x00ff9, 0x00ffb, 0x01ff8, 0x01ffb, 0x03ff8, 0x03ff9, 0x0fff1, 0x0fff2,
        0x1ffea, 0x1ffeb, 0x3ffe1, 0x3ffe2, 0x3ffea, 0x3ffe3, 0x3ffe6, 0x3ffe7, 0x3ffeb, 0xfffe6,
        0x7ffe2, 0xfffe7, 0xfffe8, 0xfffe9, 0xfffea, 0xfffeb, 0xfffec, 0x7ffe3, 0xfffed, 0xfffee,
        0xfffef, 0xffff0, 0x7ffe4, 0xffff1, 0x3ffec, 0xffff2, 0xffff3, 0x7ffe5, 0x7ffe6, 0xffff4,
        0xffff5, 0xffff6, 0xffff7, 0xffff8, 0xffff9, 0xffffa, 0xffffb, 0xffffc, 0xffffd, 0xffffe,
        0xfffff,
    ],
};
const T_ENV_BAL_1_5: HuffBook = HuffBook {
    lav: 24,
    bits: &[
        16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 12, 11, 9, 7, 5, 3,
        1, 2, 4, 6, 8, 11, 12, 15, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 17, 17, 17, 17,
        17,
    ],
    codes: &[
        0x0ffe4, 0x0ffe5, 0x0ffe6, 0x0ffe7, 0x0ffe8, 0x0ffe9, 0x0ffea, 0x0ffeb, 0x0ffec, 0x0ffed,
        0x0ffee, 0x0ffef, 0x0fff0, 0x0fff1, 0x0fff2, 0x0fff3, 0x0fff4, 0x0ffe2, 0x00ffc, 0x007fc,
        0x001fe, 0x0007e, 0x0001e, 0x00006, 0x00000, 0x00002, 0x0000e, 0x0003e, 0x000fe, 0x007fd,
        0x00ffd, 0x07ff0, 0x0ffe3, 0x0fff5, 0x0fff6, 0x0fff7, 0x0fff8, 0x0fff9, 0x0fffa, 0x1fff6,
        0x1fff7, 0x1fff8, 0x1fff9, 0x1fffa, 0x1fffb, 0x1fffc, 0x1fffd, 0x1fffe, 0x1ffff,
    ],
};
const F_ENV_BAL_1_5: HuffBook = HuffBook {
    lav: 24,
    bits: &[
        18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 16, 17, 14, 11, 11, 8, 7, 4, 2,
        1, 3, 5, 6, 9, 11, 12, 15, 16, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 19,
        19,
    ],
    codes: &[
        0x3ffe2, 0x3ffe3, 0x3ffe4, 0x3ffe5, 0x3ffe6, 0x3ffe7, 0x3ffe8, 0x3ffe9, 0x3ffea, 0x3ffeb,
        0x3ffec, 0x3ffed, 0x3ffee, 0x3ffef, 0x3fff0, 0x0fff7, 0x1fff0, 0x03ffc, 0x007fe, 0x007fc,
        0x000fe, 0x0007e, 0x0000e, 0x00002, 0x00000, 0x00006, 0x0001e, 0x0003e, 0x001fe, 0x007fd,
        0x00ffe, 0x07ffa, 0x0fff6, 0x3fff1, 0x3fff2, 0x3fff3, 0x3fff4, 0x3fff5, 0x3fff6, 0x3fff7,
        0x3fff8, 0x3fff9, 0x3fffa, 0x3fffb, 0x3fffc, 0x3fffd, 0x3fffe, 0x7fffe, 0x7ffff,
    ],
};
const T_ENV_3: HuffBook = HuffBook {
    lav: 31,
    bits: &[
        18, 18, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 17, 16, 16, 16, 14, 14,
        14, 13, 12, 11, 8, 6, 4, 2, 1, 3, 5, 7, 9, 11, 13, 14, 14, 15, 16, 17, 18, 19, 19, 19, 19,
        19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19,
    ],
    codes: &[
        0x3ffed, 0x3ffee, 0x7ffde, 0x7ffdf, 0x7ffe0, 0x7ffe1, 0x7ffe2, 0x7ffe3, 0x7ffe4, 0x7ffe5,
        0x7ffe6, 0x7ffe7, 0x7ffe8, 0x7ffe9, 0x7ffea, 0x7ffeb, 0x7ffec, 0x1fff4, 0x0fff7, 0x0fff9,
        0x0fff8, 0x03ffb, 0x03ffa, 0x03ff8, 0x01ffa, 0x00ffc, 0x007fc, 0x000fe, 0x0003e, 0x0000e,
        0x00002, 0x00000, 0x00006, 0x0001e, 0x0007e, 0x001fe, 0x007fd, 0x01ffb, 0x03ff9, 0x03ffc,
        0x07ffa, 0x0fff6, 0x1fff5, 0x3ffec, 0x7ffed, 0x7ffee, 0x7ffef, 0x7fff0, 0x7fff1, 0x7fff2,
        0x7fff3, 0x7fff4, 0x7fff5, 0x7fff6, 0x7fff7, 0x7fff8, 0x7fff9, 0x7fffa, 0x7fffb, 0x7fffc,
        0x7fffd, 0x7fffe, 0x7ffff,
    ],
};
const F_ENV_3: HuffBook = HuffBook {
    lav: 31,
    bits: &[
        20, 20, 20, 20, 20, 20, 20, 18, 19, 19, 19, 19, 18, 18, 20, 19, 17, 18, 17, 16, 16, 15, 14,
        12, 11, 10, 9, 8, 6, 4, 2, 1, 3, 5, 8, 9, 10, 11, 12, 13, 14, 15, 15, 16, 16, 17, 17, 18,
        18, 18, 20, 19, 19, 19, 20, 19, 19, 20, 20, 20, 20, 20, 20,
    ],
    codes: &[
        0xffff0, 0xffff1, 0xffff2, 0xffff3, 0xffff4, 0xffff5, 0xffff6, 0x3fff3, 0x7fff5, 0x7ffee,
        0x7ffef, 0x7fff6, 0x3fff4, 0x3fff2, 0xffff7, 0x7fff0, 0x1fff5, 0x3fff0, 0x1fff4, 0x0fff7,
        0x0fff6, 0x07ff8, 0x03ffb, 0x00ffd, 0x007fd, 0x003fd, 0x001fd, 0x000fd, 0x0003e, 0x0000e,
        0x00002, 0x00000, 0x00006, 0x0001e, 0x000fc, 0x001fc, 0x003fc, 0x007fc, 0x00ffc, 0x01ffc,
        0x03ffa, 0x07ff9, 0x07ffa, 0x0fff8, 0x0fff9, 0x1fff6, 0x1fff7, 0x3fff5, 0x3fff6, 0x3fff1,
        0xffff8, 0x7fff1, 0x7fff2, 0x7fff3, 0xffff9, 0x7fff7, 0x7fff4, 0xffffa, 0xffffb, 0xffffc,
        0xffffd, 0xffffe, 0xfffff,
    ],
};
const T_ENV_BAL_3: HuffBook = HuffBook {
    lav: 12,
    bits: &[
        13, 13, 13, 13, 13, 13, 13, 12, 8, 7, 4, 3, 1, 2, 5, 6, 9, 13, 13, 13, 13, 13, 13, 14, 14,
    ],
    codes: &[
        0x1ff2, 0x1ff3, 0x1ff4, 0x1ff5, 0x1ff6, 0x1ff7, 0x1ff8, 0x0ff8, 0x00fe, 0x007e, 0x000e,
        0x0006, 0x0000, 0x0002, 0x001e, 0x003e, 0x01fe, 0x1ff9, 0x1ffa, 0x1ffb, 0x1ffc, 0x1ffd,
        0x1ffe, 0x3ffe, 0x3fff,
    ],
};
const F_ENV_BAL_3: HuffBook = HuffBook {
    lav: 12,
    bits: &[
        13, 13, 13, 13, 13, 14, 14, 11, 8, 7, 4, 2, 1, 3, 5, 6, 9, 12, 13, 14, 14, 14, 14, 14, 14,
    ],
    codes: &[
        0x1ff7, 0x1ff8, 0x1ff9, 0x1ffa, 0x1ffb, 0x3ff8, 0x3ff9, 0x07fc, 0x00fe, 0x007e, 0x000e,
        0x0002, 0x0000, 0x0006, 0x001e, 0x003e, 0x01fe, 0x0ffa, 0x1ff6, 0x3ffa, 0x3ffb, 0x3ffc,
        0x3ffd, 0x3ffe, 0x3fff,
    ],
};
const T_NOISE_3: HuffBook = HuffBook {
    lav: 31,
    bits: &[
        13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13,
        13, 13, 13, 11, 8, 6, 4, 3, 1, 2, 5, 8, 10, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13,
        13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 14, 14,
    ],
    codes: &[
        0x1fce, 0x1fcf, 0x1fd0, 0x1fd1, 0x1fd2, 0x1fd3, 0x1fd4, 0x1fd5, 0x1fd6, 0x1fd7, 0x1fd8,
        0x1fd9, 0x1fda, 0x1fdb, 0x1fdc, 0x1fdd, 0x1fde, 0x1fdf, 0x1fe0, 0x1fe1, 0x1fe2, 0x1fe3,
        0x1fe4, 0x1fe5, 0x1fe6, 0x1fe7, 0x07f2, 0x00fd, 0x003e, 0x000e, 0x0006, 0x0000, 0x0002,
        0x001e, 0x00fc, 0x03f8, 0x1fcc, 0x1fe8, 0x1fe9, 0x1fea, 0x1feb, 0x1fec, 0x1fcd, 0x1fed,
        0x1fee, 0x1fef, 0x1ff0, 0x1ff1, 0x1ff2, 0x1ff3, 0x1ff4, 0x1ff5, 0x1ff6, 0x1ff7, 0x1ff8,
        0x1ff9, 0x1ffa, 0x1ffb, 0x1ffc, 0x1ffd, 0x1ffe, 0x3ffe, 0x3fff,
    ],
};
const T_NOISE_BAL_3: HuffBook = HuffBook {
    lav: 12,
    bits: &[
        8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 5, 2, 1, 3, 6, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8,
    ],
    codes: &[
        0xec, 0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0x1c, 0x02, 0x00, 0x06, 0x3a,
        0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe, 0xff,
    ],
};

/// All SBR Huffman books, for structural validation.
#[cfg(test)]
const ALL_BOOKS: [&HuffBook; 10] = [
    &T_ENV_1_5,
    &F_ENV_1_5,
    &T_ENV_BAL_1_5,
    &F_ENV_BAL_1_5,
    &T_ENV_3,
    &F_ENV_3,
    &T_ENV_BAL_3,
    &F_ENV_BAL_3,
    &T_NOISE_3,
    &T_NOISE_BAL_3,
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
        "AAC SBR Huffman codeword not in codebook".into(),
    ))
}

/// Previous frame's last envelope/noise values for one
/// channel, the reference for time-delta decoding of the
/// first envelope/noise floor. Values are the raw
/// quantized scalefactors as decoded (balance values for
/// a coupled second channel).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbrPrevChannel {
    pub envelope: Vec<i16>,
    /// Frequency resolution of `envelope` (true = high).
    pub envelope_freq_res: bool,
    pub noise: Vec<i16>,
}

/// One channel's decoded stage-2 data: raw quantized
/// envelope/noise scalefactors (not dequantized, coupled
/// pair not unmapped).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbrChannelData {
    /// `bs_invf_mode` per noise band (0..=3).
    pub invf_modes: Vec<u8>,
    /// Per-envelope scalefactors, band count per the
    /// envelope's frequency resolution.
    pub envelopes: Vec<Vec<i16>>,
    /// Per-noise-floor levels, `num_noise_bands` each.
    pub noise: Vec<Vec<i16>>,
    /// `bs_add_harmonic` per high-resolution band when
    /// the sinusoidal-coding flag was set.
    pub add_harmonic: Option<Vec<bool>>,
}

/// A fully decoded `sbr_extension_data` payload
/// (stage 1 + stage 2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbrDecoded {
    pub extension: SbrExtension,
    /// Effective header (this payload's, or the caller's
    /// fallback when `bs_header_flag` was clear).
    pub header: SbrHeader,
    pub tables: SbrBandTables,
    pub channels: Vec<SbrChannelData>,
    /// `bs_extension_id` of the first extension element
    /// (2 = Parametric Stereo) when extended data was
    /// present; its payload is not decoded.
    pub extension_id: Option<u8>,
    /// Bits of `sbr_extension` payload skipped.
    pub extension_bits: usize,
    /// Total payload bits consumed, extension included.
    pub bits_consumed: usize,
    /// Remaining fill bits after the SBR syntax.
    pub unparsed_bits: usize,
}

/// Effective amplitude resolution for a channel: a single
/// FIXFIX envelope forces 1.5 dB (`bs_amp_res` = 0).
fn effective_amp_res(header: &SbrHeader, grid: &SbrChannelGrid) -> bool {
    if grid.frame_class == SbrFrameClass::FixFix && grid.num_env == 1 {
        false
    } else {
        header.amp_res
    }
}

/// Envelope Huffman books and start-value width/offset
/// for (balance, amp_res_3db).
fn env_books(
    balance: bool,
    amp_res_3db: bool,
) -> (&'static HuffBook, &'static HuffBook, usize, i16) {
    match (balance, amp_res_3db) {
        (false, false) => (&T_ENV_1_5, &F_ENV_1_5, 7, 0),
        (false, true) => (&T_ENV_3, &F_ENV_3, 6, 0),
        (true, false) => (&T_ENV_BAL_1_5, &F_ENV_BAL_1_5, 6, 24),
        (true, true) => (&T_ENV_BAL_3, &F_ENV_BAL_3, 5, 12),
    }
}

/// Reference index into the previous envelope for band
/// `j` of the current one when frequency resolution
/// changes (spec band-count remapping; `odd` is
/// `n_high & 1`).
fn prev_band_index(j: usize, cur_high: bool, prev_high: bool, odd: usize) -> usize {
    match (cur_high, prev_high) {
        (true, false) => (j + odd) >> 1,
        (false, true) => {
            if j == 0 {
                0
            } else {
                2 * j - odd
            }
        }
        _ => j,
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_envelopes(
    bits: &mut Bits,
    grid: &SbrChannelGrid,
    tables: &SbrBandTables,
    balance: bool,
    amp_res_3db: bool,
    prev: Option<&SbrPrevChannel>,
) -> DecodeResult<Vec<Vec<i16>>> {
    let (t_book, f_book, start_bits, start_offset) = env_books(balance, amp_res_3db);
    let odd = (tables.high.len() - 1) & 1;
    let mut envelopes: Vec<Vec<i16>> = Vec::with_capacity(grid.num_env);
    for env in 0..grid.num_env {
        let cur_high = grid.freq_res[env];
        let bands = tables.num_env_bands(cur_high);
        let mut values = Vec::with_capacity(bands);
        if !grid.df_env[env] {
            // Delta in frequency: start value, then deltas
            // along the bands.
            let mut value = bits.get(start_bits)? as i16 - start_offset;
            values.push(value);
            for _ in 1..bands {
                value += huff_dec(bits, f_book)?;
                values.push(value);
            }
        } else {
            // Delta in time against the previous envelope
            // (this frame's, or the caller's previous
            // frame for the first envelope).
            let (prev_values, prev_high): (&[i16], bool) = if env > 0 {
                (&envelopes[env - 1], grid.freq_res[env - 1])
            } else {
                let prev = prev.ok_or_else(|| {
                    DecodeError::Invalid(
                        "AAC SBR time-delta envelope without previous frame values".into(),
                    )
                })?;
                (&prev.envelope, prev.envelope_freq_res)
            };
            if prev_values.len() != tables.num_env_bands(prev_high) {
                return Err(DecodeError::Invalid(format!(
                    "AAC SBR previous envelope has {} bands, expected {}",
                    prev_values.len(),
                    tables.num_env_bands(prev_high)
                )));
            }
            for j in 0..bands {
                let reference = prev_values[prev_band_index(j, cur_high, prev_high, odd)];
                values.push(reference + huff_dec(bits, t_book)?);
            }
        }
        envelopes.push(values);
    }
    Ok(envelopes)
}

fn decode_noise(
    bits: &mut Bits,
    grid: &SbrChannelGrid,
    tables: &SbrBandTables,
    balance: bool,
    prev: Option<&SbrPrevChannel>,
) -> DecodeResult<Vec<Vec<i16>>> {
    // Noise time deltas use the noise books; frequency
    // deltas use the 3 dB envelope (balance) book.
    let (t_book, f_book, start_offset) = if balance {
        (&T_NOISE_BAL_3, &F_ENV_BAL_3, 12)
    } else {
        (&T_NOISE_3, &F_ENV_3, 0)
    };
    let bands = tables.num_noise_bands();
    let mut noise: Vec<Vec<i16>> = Vec::with_capacity(grid.num_noise);
    for n in 0..grid.num_noise {
        let mut values = Vec::with_capacity(bands);
        if !grid.df_noise[n] {
            let mut value = bits.get(5)? as i16 - start_offset;
            values.push(value);
            for _ in 1..bands {
                value += huff_dec(bits, f_book)?;
                values.push(value);
            }
        } else {
            let prev_values: &[i16] = if n > 0 {
                &noise[n - 1]
            } else {
                let prev = prev.ok_or_else(|| {
                    DecodeError::Invalid(
                        "AAC SBR time-delta noise floor without previous frame values".into(),
                    )
                })?;
                &prev.noise
            };
            if prev_values.len() != bands {
                return Err(DecodeError::Invalid(format!(
                    "AAC SBR previous noise floor has {} bands, expected {bands}",
                    prev_values.len()
                )));
            }
            for &reference in prev_values {
                values.push(reference + huff_dec(bits, t_book)?);
            }
        }
        noise.push(values);
    }
    Ok(noise)
}

/// Decode one `sbr_extension_data` payload end to end:
/// stage-1 syntax, band-table derivation, inverse
/// filtering modes, envelope/noise Huffman data,
/// sinusoidal flags and the extension container.
/// `fallback_header` supplies the header when this
/// payload carries none; `sample_rate` is the SBR
/// (output) rate; `prev` holds per-channel previous
/// frame values for time-delta decoding (empty/`None`
/// entries are fine when the first envelope and noise
/// floor are frequency-delta coded).
#[allow(clippy::too_many_arguments)]
pub fn decode_sbr_extension_data(
    data: &[u8],
    start_bit: usize,
    bit_len: usize,
    id_aac: u8,
    crc: bool,
    fallback_header: Option<SbrHeader>,
    sample_rate: u32,
    prev: &[Option<SbrPrevChannel>],
) -> DecodeResult<SbrDecoded> {
    let extension = parse_sbr_extension_data(data, start_bit, bit_len, id_aac, crc)?;
    let header = extension.header.or(fallback_header).ok_or_else(|| {
        DecodeError::Invalid("AAC SBR payload without header or fallback header".into())
    })?;
    let tables = derive_sbr_band_tables(&header, sample_rate)?;
    let coupling = extension.coupling.unwrap_or(false);
    let mut bits = Bits {
        data,
        pos: start_bit + extension.bits_consumed,
        end: start_bit + bit_len,
    };
    let n_ch = extension.channels.len();
    let prev_of = |ch: usize| prev.get(ch).and_then(|p| p.as_ref());

    // sbr_invf: shared for a coupled pair.
    let mut invf: Vec<Vec<u8>> = Vec::with_capacity(n_ch);
    for ch in 0..n_ch {
        if coupling && ch == 1 {
            invf.push(invf[0].clone());
        } else {
            let mut modes = Vec::with_capacity(tables.num_noise_bands());
            for _ in 0..tables.num_noise_bands() {
                modes.push(bits.get(2)? as u8);
            }
            invf.push(modes);
        }
    }

    // Envelope/noise order: coupled pairs interleave
    // env0, noise0, env1 (balance), noise1 (balance);
    // uncoupled pairs send both envelopes first.
    let mut envelopes: Vec<Vec<Vec<i16>>> = vec![Vec::new(); n_ch];
    let mut noise: Vec<Vec<Vec<i16>>> = vec![Vec::new(); n_ch];
    let balance = |ch: usize| coupling && ch == 1;
    let amp = |ch: usize| effective_amp_res(&header, &extension.channels[ch]);
    envelopes[0] = decode_envelopes(
        &mut bits,
        &extension.channels[0],
        &tables,
        false,
        amp(0),
        prev_of(0),
    )?;
    if n_ch == 2 && coupling {
        noise[0] = decode_noise(
            &mut bits,
            &extension.channels[0],
            &tables,
            false,
            prev_of(0),
        )?;
        envelopes[1] = decode_envelopes(
            &mut bits,
            &extension.channels[1],
            &tables,
            true,
            amp(1),
            prev_of(1),
        )?;
    } else if n_ch == 2 {
        envelopes[1] = decode_envelopes(
            &mut bits,
            &extension.channels[1],
            &tables,
            false,
            amp(1),
            prev_of(1),
        )?;
        noise[0] = decode_noise(
            &mut bits,
            &extension.channels[0],
            &tables,
            false,
            prev_of(0),
        )?;
    } else {
        noise[0] = decode_noise(
            &mut bits,
            &extension.channels[0],
            &tables,
            false,
            prev_of(0),
        )?;
    }
    if n_ch == 2 {
        noise[1] = decode_noise(
            &mut bits,
            &extension.channels[1],
            &tables,
            balance(1),
            prev_of(1),
        )?;
    }

    // Sinusoidal coding flags, per channel.
    let mut channels = Vec::with_capacity(n_ch);
    for ch in 0..n_ch {
        let add_harmonic = if bits.flag()? {
            let mut flags = Vec::with_capacity(tables.num_env_bands(true));
            for _ in 0..tables.num_env_bands(true) {
                flags.push(bits.flag()?);
            }
            Some(flags)
        } else {
            None
        };
        channels.push(SbrChannelData {
            invf_modes: std::mem::take(&mut invf[ch]),
            envelopes: std::mem::take(&mut envelopes[ch]),
            noise: std::mem::take(&mut noise[ch]),
            add_harmonic,
        });
    }

    // sbr_extension container: size in bytes (15 escapes
    // to an 8-bit count added on), then that many bytes
    // of extension elements (PS rides here; not decoded).
    let (extension_id, extension_bits) = if bits.flag()? {
        let mut count = bits.get(4)? as usize;
        if count == 15 {
            count += bits.get(8)? as usize;
        }
        let ext_bits = count * 8;
        if bits.end - bits.pos < ext_bits {
            return Err(DecodeError::Invalid(
                "AAC SBR extension container truncated".into(),
            ));
        }
        let id = if count > 0 {
            Some(bits.get(2)? as u8)
        } else {
            None
        };
        bits.pos += ext_bits - if count > 0 { 2 } else { 0 };
        (id, ext_bits)
    } else {
        (None, 0)
    };

    let bits_consumed = bits.pos - start_bit;
    Ok(SbrDecoded {
        extension,
        header,
        tables,
        channels,
        extension_id,
        extension_bits,
        bits_consumed,
        unparsed_bits: bit_len - bits_consumed,
    })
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
        /// Header with spec-default extra groups
        /// (freq_scale 2, alter_scale 1, noise_bands 2).
        fn header2(&mut self, amp_res: bool, start_freq: u32, stop_freq: u32, xover_band: u32) {
            self.flag(true); // header_flag
            self.flag(amp_res);
            self.put(start_freq, 4);
            self.put(stop_freq, 4);
            self.put(xover_band, 3);
            self.put(0, 2); // reserved
            self.flag(false);
            self.flag(false);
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
    fn header_struct(
        start_freq: u8,
        stop_freq: u8,
        xover_band: u8,
        freq_scale: u8,
        alter_scale: bool,
        noise_bands: u8,
    ) -> SbrHeader {
        SbrHeader {
            amp_res: false,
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
    fn band_tables_44100_hand_derived() {
        // Hand derivation (44.1 kHz, start 4, stop 8,
        // xover 0, freq_scale 2, alter 1, noise_bands 2):
        // start_min = NINT(4000*128/44100) = 12, offset
        // row 44.1k[4] = 1, so k0 = 13. stop_min =
        // NINT(8000*128/44100) = 23; geometric stop vector
        // 23,25,27,29,32,34,37,40,43,47,51,55,59,64 has
        // sorted steps [2,2,2,2,3,3,3,3,4,4,4,4,5], and
        // k2 = 23 + (2+2+2+2+3+3+3+3) = 43.
        // k2/k0 = 3.31 > 2.2449, so two regions split at
        // k1 = 26. Region 13..26 at 10 bands/octave:
        // 2*NINT(5*log2(2)) = 10 bands, geometric borders
        // 13,14,15,16,17,18,20,21,23,24,26, widths sorted
        // [1,1,1,1,1,1,1,2,2,2]. Region 26..43 warped
        // 1.3: 2*NINT(5/1.3*log2(43/26)) = 6 bands,
        // borders 26,28,31,33,36,40,43, widths sorted
        // [2,2,3,3,3,4] (no boundary shrink). Cumulative
        // widths give the master table below.
        // n_high = 16, n_low = 8, low borders are
        // high[0], high[2], high[4], ...; NQ =
        // NINT(2*log2(43/13)) = 3, noise borders picked
        // from low at indices 0, 2, 5, 8.
        let tables = derive_sbr_band_tables(&header_struct(4, 8, 0, 2, true, 2), 44_100).unwrap();
        assert_eq!((tables.k0, tables.k2, tables.kx), (13, 43, 13));
        assert_eq!(
            tables.master,
            vec![13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 26, 28, 30, 33, 36, 39, 43]
        );
        assert_eq!(tables.high, tables.master);
        assert_eq!(tables.low, vec![13, 15, 17, 19, 22, 26, 30, 36, 43]);
        assert_eq!(tables.noise, vec![13, 17, 26, 43]);
        assert_eq!(tables.num_env_bands(true), 16);
        assert_eq!(tables.num_env_bands(false), 8);
        assert_eq!(tables.num_noise_bands(), 3);

        // Crossover 1: kx = master[1] = 14, n_high = 15
        // (odd), n_low = 8, low borders high[0], high[1],
        // high[3], high[5], ...; NQ = NINT(2*log2(43/14))
        // = 3.
        let tables = derive_sbr_band_tables(&header_struct(4, 8, 1, 2, true, 2), 44_100).unwrap();
        assert_eq!(tables.kx, 14);
        assert_eq!(
            tables.high,
            vec![14, 15, 16, 17, 18, 19, 20, 22, 24, 26, 28, 30, 33, 36, 39, 43]
        );
        assert_eq!(tables.low, vec![14, 15, 17, 19, 22, 26, 30, 36, 43]);
        assert_eq!(tables.noise, vec![14, 17, 26, 43]);

        // 48 kHz, same header: start_min =
        // NINT(4000*128/48000) = 11, k0 = 12; stop_min =
        // NINT(8000*128/48000) = 21, sorted stop steps
        // [2,2,2,2,3,3,3,3,4,4,5,5,5], k2 = 21+20 = 41.
        let tables = derive_sbr_band_tables(&header_struct(4, 8, 0, 2, true, 2), 48_000).unwrap();
        assert_eq!((tables.k0, tables.k2), (12, 41));
        assert_eq!(
            tables.master,
            vec![12, 13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 26, 28, 31, 34, 37, 41]
        );
        // NQ = NINT(2*log2(41/12)) = 4.
        assert_eq!(tables.noise, vec![12, 16, 20, 28, 41]);
    }

    #[test]
    fn band_tables_linear_unwarped_and_invalid() {
        // start 5, stop 7 at 44.1 kHz: k0 = 12+2 = 14,
        // k2 = 23 + (2+2+2+2+3+3+3) = 40, span 26.
        // Linear (freq_scale 0), alter 0: dk = 1, 26 bands
        // of width 1.
        let t = derive_sbr_band_tables(&header_struct(5, 7, 0, 0, false, 2), 44_100).unwrap();
        assert_eq!(t.master, (14..=40).collect::<Vec<u8>>());
        // Linear, alter 1: dk = 2, 14 bands summing to 28,
        // residual -2 narrows the first two bands to 1.
        let t = derive_sbr_band_tables(&header_struct(5, 7, 0, 0, true, 2), 44_100).unwrap();
        assert_eq!(
            t.master,
            vec![14, 15, 16, 18, 20, 22, 24, 26, 28, 30, 32, 34, 36, 38, 40]
        );
        // Log scale 2, alter 0 (no warp): upper region
        // 28..40 gets 2*NINT(5*log2(40/28)) = 6 bands with
        // sorted widths [1,2,2,2,2,3]; the leading 1 would
        // shrink across the boundary (lower widest is 2),
        // so 1 moves from the widest band: [2,2,2,2,2,2].
        let t = derive_sbr_band_tables(&header_struct(5, 7, 0, 2, false, 2), 44_100).unwrap();
        assert_eq!(
            t.master,
            vec![14, 15, 16, 17, 18, 19, 20, 22, 24, 26, 28, 30, 32, 34, 36, 38, 40]
        );
        // stop_freq 14: k2 = min(64, 2*k0) = 26 for
        // start 4 (k0 = 13).
        let t = derive_sbr_band_tables(&header_struct(4, 14, 0, 2, true, 2), 44_100).unwrap();
        assert_eq!((t.k0, t.k2), (13, 26));
        // Invalid: span 8..64 exceeds the 35-band limit at
        // 44.1 kHz; xover beyond the master table; zero
        // sample rate.
        assert!(derive_sbr_band_tables(&header_struct(0, 13, 0, 2, true, 2), 44_100).is_err());
        assert!(derive_sbr_band_tables(&header_struct(4, 0, 7, 3, true, 2), 44_100).is_err());
        assert!(derive_sbr_band_tables(&header_struct(4, 8, 0, 2, true, 2), 0).is_err());
    }

    #[test]
    fn huffman_books_are_complete_prefix_codes() {
        for book in ALL_BOOKS {
            assert_eq!(book.codes.len(), book.bits.len());
            assert_eq!(book.codes.len(), 2 * book.lav as usize + 1);
            // Kraft sum exactly 1 (scaled by 2^20).
            let kraft: u64 = book.bits.iter().map(|&b| 1u64 << (20 - b)).sum();
            assert_eq!(kraft, 1 << 20, "book lav {}", book.lav);
            for (i, (&code, &len)) in book.codes.iter().zip(book.bits).enumerate() {
                assert!(len >= 1 && len <= 20);
                assert!(code < (1u32 << len), "codeword fits its length");
                // No codeword is a prefix of another.
                for (j, (&other, &olen)) in book.codes.iter().zip(book.bits).enumerate() {
                    if i != j && olen >= len {
                        assert_ne!(other >> (olen - len), code, "prefix collision");
                    }
                }
            }
            // Zero delta is codeword 0 in every book
            // (2 bits in the 1.5 dB envelope books, 1 bit
            // elsewhere); extremes round-trip.
            let zero = book.lav as usize;
            assert_eq!(book.codes[zero], 0);
            assert!(book.bits[zero] <= 2);
            for delta in [-book.lav, -1, 0, 1, book.lav] {
                let i = (delta + book.lav) as usize;
                let mut w = Writer::default();
                w.put(book.codes[i], book.bits[i] as usize);
                let data = w.bytes();
                let mut bits = Bits {
                    data: &data,
                    pos: 0,
                    end: w.bits.len(),
                };
                assert_eq!(huff_dec(&mut bits, book).unwrap(), delta);
                assert_eq!(bits.pos, w.bits.len());
            }
        }
    }

    #[test]
    fn mono_envelope_and_noise_decode() {
        // 44.1 kHz header as in band_tables_44100 (16 high
        // bands, 8 low, NQ 3), amp_res 0 = 1.5 dB.
        let mut w = Writer::default();
        w.header2(false, 4, 8, 0);
        w.flag(false); // data_extra
        w.put(0, 2); // FIXFIX
        w.put(1, 2); // num_env = 2
        w.flag(true); // freq_res high
        w.flag(false); // df_env[0] frequency
        w.flag(true); // df_env[1] time
        w.flag(false); // df_noise[0]
        w.flag(false); // df_noise[1]
        for mode in [0u32, 1, 2] {
            w.put(mode, 2); // invf modes (NQ = 3)
        }
        // Envelope 0: start 40, frequency deltas.
        w.put(40, 7);
        for d in [1, 1, -2, 0, 3, -3, 0, 0, 1, -1, 2, 0, -2, 1, 0] {
            w.huff(&F_ENV_1_5, d);
        }
        // Envelope 1: time deltas, +2 on band 0, -1 last.
        w.huff(&T_ENV_1_5, 2);
        for _ in 0..14 {
            w.huff(&T_ENV_1_5, 0);
        }
        w.huff(&T_ENV_1_5, -1);
        // Noise 0: start 10, deltas +1, -2 (3 dB env book).
        w.put(10, 5);
        w.huff(&F_ENV_3, 1);
        w.huff(&F_ENV_3, -2);
        // Noise 1: start 12, zero deltas.
        w.put(12, 5);
        w.huff(&F_ENV_3, 0);
        w.huff(&F_ENV_3, 0);
        // Sinusoidal flags: first and last high band.
        w.flag(true);
        w.flag(true);
        for _ in 0..14 {
            w.flag(false);
        }
        w.flag(true);
        w.flag(false); // no extended data
        let data = w.bytes();
        let decoded =
            decode_sbr_extension_data(&data, 0, w.bits.len(), 0, false, None, 44_100, &[]).unwrap();
        assert_eq!(decoded.tables.k0, 13);
        assert_eq!(decoded.channels.len(), 1);
        let ch = &decoded.channels[0];
        assert_eq!(ch.invf_modes, vec![0, 1, 2]);
        assert_eq!(
            ch.envelopes[0],
            vec![40, 41, 42, 40, 40, 43, 40, 40, 40, 41, 40, 42, 42, 40, 41, 41]
        );
        assert_eq!(
            ch.envelopes[1],
            vec![42, 41, 42, 40, 40, 43, 40, 40, 40, 41, 40, 42, 42, 40, 41, 40]
        );
        assert_eq!(ch.noise, vec![vec![10, 11, 9], vec![12, 12, 12]]);
        let harm = ch.add_harmonic.as_ref().unwrap();
        assert_eq!(harm.len(), 16);
        assert!(harm[0] && harm[15] && harm[1..15].iter().all(|&f| !f));
        assert_eq!(decoded.extension_id, None);
        assert_eq!(decoded.bits_consumed, w.bits.len());
        assert_eq!(decoded.unparsed_bits, 0);
    }

    #[test]
    fn coupled_pair_balance_decode() {
        // amp_res 1 = 3 dB, xover 1 (15 high / 8 low
        // bands, NQ 3), coupled CPE, FIXFIX 2 envelopes at
        // low resolution, all frequency-delta coded.
        let mut w = Writer::default();
        w.header2(true, 4, 8, 1);
        w.flag(false); // data_extra
        w.flag(true); // coupling
        w.put(0, 2); // FIXFIX
        w.put(1, 2); // num_env = 2
        w.flag(false); // freq_res low
        for _ in 0..4 {
            w.flag(false); // df_env ch0+ch1 (mirrored grid)
        }
        for _ in 0..4 {
            w.flag(false); // df_noise ch0+ch1
        }
        for mode in [3u32, 2, 1] {
            w.put(mode, 2); // shared invf modes
        }
        // env0 (level, 3 dB): start 20 (6 bits), flat.
        for _ in 0..2 {
            w.put(20, 6);
            for _ in 0..7 {
                w.huff(&F_ENV_3, 0);
            }
        }
        // noise0 (level, 2 floors): start 9, deltas +1, +1.
        for _ in 0..2 {
            w.put(9, 5);
            w.huff(&F_ENV_3, 1);
            w.huff(&F_ENV_3, 1);
        }
        // env1 (balance, 3 dB): start raw 12+2 (5 bits),
        // deltas +1, -1, then flat -> 2,3,2,2,...
        for _ in 0..2 {
            w.put(14, 5);
            w.huff(&F_ENV_BAL_3, 1);
            w.huff(&F_ENV_BAL_3, -1);
            for _ in 0..5 {
                w.huff(&F_ENV_BAL_3, 0);
            }
        }
        // noise1 (balance, 2 floors): start raw 12-1,
        // deltas +2, -2.
        for _ in 0..2 {
            w.put(11, 5);
            w.huff(&F_ENV_BAL_3, 2);
            w.huff(&F_ENV_BAL_3, -2);
        }
        w.flag(false); // no harmonics ch0
        w.flag(false); // no harmonics ch1
                       // Extended data: 1 byte, extension id 2 (PS).
        w.flag(true);
        w.put(1, 4);
        w.put(2, 2);
        w.put(0, 6);
        let data = w.bytes();
        let decoded =
            decode_sbr_extension_data(&data, 0, w.bits.len(), 1, false, None, 44_100, &[]).unwrap();
        assert_eq!(decoded.channels.len(), 2);
        let (a, b) = (&decoded.channels[0], &decoded.channels[1]);
        assert_eq!(a.invf_modes, vec![3, 2, 1]);
        assert_eq!(b.invf_modes, a.invf_modes);
        assert_eq!(a.envelopes, vec![vec![20; 8], vec![20; 8]]);
        assert_eq!(a.noise, vec![vec![9, 10, 11], vec![9, 10, 11]]);
        assert_eq!(b.envelopes, vec![vec![2, 3, 2, 2, 2, 2, 2, 2]; 2]);
        assert_eq!(b.noise, vec![vec![-1, 1, -1], vec![-1, 1, -1]]);
        assert_eq!(decoded.extension_id, Some(2));
        assert_eq!(decoded.extension_bits, 8);
        assert_eq!(decoded.bits_consumed, w.bits.len());
        assert_eq!(decoded.unparsed_bits, 0);
    }

    #[test]
    fn time_delta_against_previous_frame_and_res_change() {
        // VARFIX, 2 envelopes: low then high resolution,
        // both time-delta; noise floors time then
        // frequency. Header defaults at 44.1 kHz as above
        // (n_high 16 even, so the low->high remap is
        // k = j/2: each low value repeats twice).
        let build = || {
            let mut w = Writer::default();
            w.header2(false, 4, 8, 0);
            w.flag(false); // data_extra
            w.put(2, 2); // VARFIX
            w.put(0, 2); // var_bord_0
            w.put(1, 2); // num_rel_0 -> num_env 2
            w.put(0, 2); // rel_bord_0[0]
            w.put(0, 2); // pointer
            w.flag(false); // freq_res[0] low
            w.flag(true); // freq_res[1] high
            w.flag(true); // df_env[0] time
            w.flag(true); // df_env[1] time
            w.flag(true); // df_noise[0] time
            w.flag(false); // df_noise[1] frequency
            for _ in 0..3 {
                w.put(0, 2); // invf
            }
            for _ in 0..8 {
                w.huff(&T_ENV_1_5, 0); // env0 = previous
            }
            for _ in 0..16 {
                w.huff(&T_ENV_1_5, 0); // env1 = remapped env0
            }
            for _ in 0..3 {
                w.huff(&T_NOISE_3, 0); // noise0 = previous
            }
            w.put(3, 5); // noise1 start
            w.huff(&F_ENV_3, 0);
            w.huff(&F_ENV_3, 0);
            w.flag(false); // no harmonics
            w.flag(false); // no extended data
            w
        };
        let w = build();
        let prev = vec![Some(SbrPrevChannel {
            envelope: vec![10, 20, 30, 40, 50, 60, 70, 80],
            envelope_freq_res: false,
            noise: vec![5, 6, 7],
        })];
        let decoded =
            decode_sbr_extension_data(&w.bytes(), 0, w.bits.len(), 0, false, None, 44_100, &prev)
                .unwrap();
        let ch = &decoded.channels[0];
        assert_eq!(ch.envelopes[0], vec![10, 20, 30, 40, 50, 60, 70, 80]);
        assert_eq!(
            ch.envelopes[1],
            vec![10, 10, 20, 20, 30, 30, 40, 40, 50, 50, 60, 60, 70, 70, 80, 80]
        );
        assert_eq!(ch.noise, vec![vec![5, 6, 7], vec![3, 3, 3]]);
        assert_eq!(decoded.bits_consumed, w.bits.len());

        // Without previous values the time-delta first
        // envelope is an honest error, not a guess.
        assert!(decode_sbr_extension_data(
            &w.bytes(),
            0,
            w.bits.len(),
            0,
            false,
            None,
            44_100,
            &[],
        )
        .is_err());
    }

    #[test]
    fn stage2_malformed_payloads_error() {
        // No header in payload and no fallback.
        let mut w = Writer::default();
        w.flag(false); // header_flag
        w.flag(false); // data_extra
        w.put(0, 2);
        w.put(0, 2);
        w.flag(true);
        w.flag(false);
        w.flag(false);
        assert!(decode_sbr_extension_data(
            &w.bytes(),
            0,
            w.bits.len(),
            0,
            false,
            None,
            44_100,
            &[]
        )
        .is_err());
        // With a fallback header the same grid decodes
        // stage 1 but truncates in the envelope data.
        let fallback = header_struct(4, 8, 0, 2, true, 2);
        assert!(decode_sbr_extension_data(
            &w.bytes(),
            0,
            w.bits.len(),
            0,
            false,
            Some(fallback),
            44_100,
            &[],
        )
        .is_err());
        // Header whose band range is invalid at this rate.
        let mut w = Writer::default();
        w.header2(false, 0, 13, 0);
        w.flag(false);
        w.put(0, 2);
        w.put(0, 2);
        w.flag(true);
        w.flag(false);
        w.flag(false);
        assert!(decode_sbr_extension_data(
            &w.bytes(),
            0,
            w.bits.len(),
            0,
            false,
            None,
            44_100,
            &[]
        )
        .is_err());
    }
    #[test]
    fn band_tables_two_region_log_48k() {
        // 48 kHz, start 5 -> k0 13, stop 9 -> k2 45 (sorted
        // stop diffs), freq_scale 2 (10 bands/octave),
        // alter_scale warp on the upper region.
        let t = header_struct(5, 9, 1, 2, true, 2)
            .band_tables(48000)
            .unwrap();
        assert_eq!((t.k0, t.k2, t.kx), (13, 45, 14));
        assert_eq!(
            t.master,
            vec![13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 26, 28, 31, 34, 37, 41, 45]
        );
        assert_eq!(t.num_master_bands(), 16);
        assert_eq!(t.high, t.master[1..].to_vec());
        assert_eq!(t.num_high_bands(), 15);
        // n_high is odd (15), so low borders are high[0],
        // high[1], high[3], ... high[15] per spec.
        assert_eq!(t.low, vec![14, 15, 17, 19, 22, 26, 31, 37, 45]);
        assert_eq!(t.num_low_bands(), 8);
        assert_eq!(t.num_noise_bands(), 3);

        // Without alter_scale the upper region is unwarped
        // and carries more, narrower bands.
        let t = header_struct(5, 9, 0, 2, false, 0)
            .band_tables(48000)
            .unwrap();
        assert_eq!(
            t.master,
            vec![13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 26, 28, 30, 32, 34, 36, 39, 42, 45]
        );
        assert_eq!(t.num_noise_bands(), 1); // noise_bands 0 -> 1
    }

    #[test]
    fn band_tables_one_region_and_linear() {
        // One log region (k2/k0 = 2): 48 kHz start 8 -> 16,
        // stop 5 -> 32, freq_scale 3 (8 bands/octave).
        let t = header_struct(8, 5, 0, 3, true, 2)
            .band_tables(48000)
            .unwrap();
        assert_eq!(t.master, vec![16, 17, 19, 21, 23, 25, 27, 29, 32]);

        // Linear freq_scale 0 at 44.1 kHz: k0 8, k2 23.
        // alter_scale 0: width-1 bands, undershoot widens
        // the last band.
        let t = header_struct(0, 0, 0, 0, false, 0)
            .band_tables(44100)
            .unwrap();
        assert_eq!(
            t.master,
            vec![8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 23]
        );
        // alter_scale 1: width-2 bands, overshoot narrows
        // the first band.
        let t = header_struct(0, 0, 0, 0, true, 0)
            .band_tables(44100)
            .unwrap();
        assert_eq!(t.master, vec![8, 9, 11, 13, 15, 17, 19, 21, 23]);
    }

    #[test]
    fn band_tables_stop_freq_14_15_and_parsed_header() {
        // stop_freq 14/15 are multiples of k0, not table rows.
        let t = header_struct(5, 14, 0, 2, true, 2)
            .band_tables(48000)
            .unwrap();
        assert_eq!((t.k0, t.k2), (13, 26));
        let t = header_struct(5, 15, 0, 2, true, 2)
            .band_tables(48000)
            .unwrap();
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
        // Sample rate 0 (other rates map to the nearest
        // table rate per the spec mapping).
        assert!(header_struct(5, 9, 0, 2, true, 2).band_tables(0).is_err());
        // Empty range: 96 kHz start 15 -> k0 31, stop 0 -> 13.
        assert!(header_struct(15, 0, 0, 2, true, 2)
            .band_tables(96000)
            .is_err());
        // Span over the 48 kHz limit of 32.
        assert!(header_struct(0, 13, 0, 2, true, 2)
            .band_tables(48000)
            .is_err());
        // Zero-width log bands: k0 7 at freq_scale 1.
        assert!(header_struct(0, 5, 0, 1, true, 2)
            .band_tables(48000)
            .is_err());
        // xover_band past the master table (6 bands, xover 7).
        assert!(header_struct(11, 6, 7, 3, true, 2)
            .band_tables(48000)
            .is_err());
        // Crossover above QMF band 32 (16 kHz, xover 5 -> 34).
        assert!(header_struct(8, 0, 5, 2, true, 2)
            .band_tables(16000)
            .is_err());
        // Noise band count over 5.
        assert!(header_struct(4, 9, 0, 2, true, 3)
            .band_tables(48000)
            .is_err());
    }

    #[test]
    fn band_tables_invariants_over_all_headers() {
        let mut ok = 0usize;
        for &rate in &SBR_SAMPLE_RATES {
            // k2 is non-decreasing in stop_freq 0..=13.
            let mut last_k2 = 0u8;
            for stop in 0..=13u8 {
                if let Ok(t) = header_struct(4, stop, 0, 3, true, 0).band_tables(rate) {
                    assert!(t.k2 >= last_k2, "rate {rate} stop {stop}");
                    last_k2 = t.k2;
                }
            }
            for start in 0..=15u8 {
                for stop in 0..=15u8 {
                    for freq_scale in 0..=3u8 {
                        for alter in [false, true] {
                            let h = header_struct(start, stop, 0, freq_scale, alter, 0);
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
                                assert!((1..=5).contains(&t.num_noise_bands()));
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
