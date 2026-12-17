//! HE-AAC Spectral Band Replication, stages 1–5: parsing,
//! envelope decoding, QMF/HF adjustment and HF
//! generation for the `sbr_extension_data`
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
//! Stage 3 (QMF + HF groundwork): the 32-band complex
//! QMF analysis and 64-band synthesis filterbanks
//! ([`SbrQmfAnalysis`] / [`SbrQmfSynthesis`], direct
//! spec sums over the normative 640-tap prototype),
//! the HF patch map ([`derive_sbr_patches`] /
//! [`apply_sbr_patches`]), the limiter band table
//! ([`derive_sbr_limiter_bands`]), envelope/noise
//! dequantization including coupled-pair unmapping, and
//! per-envelope adjustment gains with limiter cap and
//! boost ([`compute_sbr_envelope_gains`]). Numerically
//! proven on synthetic signals: a band-centre tone puts
//! >99% of analysis energy in its band, and
//! analysis→synthesis (HF half zeroed) reconstructs a
//! low-band sine upsampled 2x with RMS error < 0.005.
//!
//! Stage 4 ([`SbrHfGenerator`]): HF generation end to
//! end at subband level — envelope/noise time borders
//! and the transient envelope from the grid
//! ([`derive_sbr_time_grid`]), patch transposition with
//! inverse filtering (chirp factors per `bs_invf_mode`,
//! [`sbr_chirp_factor`]; second-order LPC whitening of
//! the patch source bands), envelope gain application
//! with the §4.6.18.7.6 smoothing FIR across envelopes
//! (transient envelopes bypass it), added-noise and
//! added-sinusoid assembly, and synthesis to
//! output-rate PCM: 1024 core samples + one decoded
//! payload in, 2048 PCM samples and the 32 assembled
//! 64-band QMF slots out. Coupled pairs are unmapped
//! internally. Numerically proven on synthetic
//! spec-syntax payloads: HF band energy tracks the
//! envelope targets, silence in gives silence out, and
//! long frame sequences stay finite and bounded.
//!
//! Stage 5 (decoder wiring): the raw-data-block parser
//! ([`crate::aac_spectral`]) fully decodes SBR fill
//! payloads at twice the core rate, tracking the header
//! in force and previous envelope/noise values in its
//! tool state, and the ADTS decoder ([`crate::aac`])
//! probes for SBR fill data, reports the doubled output
//! rate, and runs one [`SbrHfGenerator`] per channel
//! over the LC core PCM. A malformed payload does not
//! sink the core: the frame is concealed (previous
//! payload reused, else interpolation upsampling) and
//! the failure recorded. Proven end to end on a
//! spec-built implicit HE-AAC ADTS stream (silent LC
//! core + SBR fill): exact doubled counts, generated HF
//! energy, headerless/time-delta frames, coupled stereo,
//! malformed-frame concealment and seek.
//!
//! MP4/M4A explicit-SBR routing runs one
//! [`SbrSynthesizer`] per channel over the LC core PCM
//! (HF adjustment via [`SbrHfAdjuster`]: gain smoothing,
//! added noise/sinusoids; concealment by low-band
//! upsampling when a frame carries no usable SBR data),
//! and `sbr_extension` element ids are named for
//! diagnostics by [`sbr_extension_id_label`] (2 =
//! Parametric Stereo).
//!
//! Parametric Stereo inside the extension container is
//! decoded by [`crate::aac_ps`].
//!
//! What is not: CRC verification, envelope
//! borders crossing the nominal frame boundary (variable
//! grids whose envelopes start/end outside `[0, 32]` QMF
//! slots are rejected by the generator and concealed by
//! the decoder, not carried over), and the normative
//! added-noise table (a deterministic local generator
//! with the same distribution is used).
//!
//! Table provenance: the envelope/noise Huffman codebooks,
//! the QMF prototype window and the start-frequency
//! offsets below are the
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
    /// present.
    pub extension_id: Option<u8>,
    /// All extension element ids seen, in order. An
    /// element with an unknown id has no length field,
    /// so it consumes the rest of the container and is
    /// the last id recorded.
    pub extension_ids: Vec<u8>,
    /// Decoded Parametric Stereo element, when the
    /// container carried one and it parsed.
    pub ps: Option<crate::aac_ps::PsDecoded>,
    /// Why a Parametric Stereo element failed to parse,
    /// when one was present but malformed. The SBR data
    /// itself still decoded; the decoder conceals the
    /// stereo reconstruction and records this.
    pub ps_error: Option<String>,
    /// Bits of `sbr_extension` payload (all elements).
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
    decode_sbr_extension_data_with_ps(
        data,
        start_bit,
        bit_len,
        id_aac,
        crc,
        fallback_header,
        sample_rate,
        prev,
        None,
    )
}

/// [`decode_sbr_extension_data`] with cross-frame
/// Parametric Stereo state (`ps_prev`: header in force
/// and time-delta references) for the extension
/// container's PS element, when present.
#[allow(clippy::too_many_arguments)]
pub fn decode_sbr_extension_data_with_ps(
    data: &[u8],
    start_bit: usize,
    bit_len: usize,
    id_aac: u8,
    crc: bool,
    fallback_header: Option<SbrHeader>,
    sample_rate: u32,
    prev: &[Option<SbrPrevChannel>],
    ps_prev: Option<&crate::aac_ps::PsPrevState>,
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
    // of extension elements. Parametric Stereo (id 2)
    // is decoded with the caller's cross-frame PS state;
    // a malformed PS element is recorded in `ps_error`
    // without sinking the SBR data. An element with an
    // unknown id has no length field, so it consumes
    // the rest of the container.
    let mut extension_ids: Vec<u8> = Vec::new();
    let mut ps = None;
    let mut ps_error = None;
    let extension_bits = if bits.flag()? {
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
        let ext_end = bits.pos + ext_bits;
        while ext_end - bits.pos >= 8 {
            let id = bits.get(2)? as u8;
            extension_ids.push(id);
            if id == crate::aac_ps::SBR_EXTENSION_PS {
                if ps.is_some() {
                    ps_error = Some(
                        "AAC SBR extension container carries two Parametric Stereo elements".into(),
                    );
                    break;
                }
                match crate::aac_ps::parse_ps_data(data, bits.pos, ext_end - bits.pos, ps_prev) {
                    Ok(decoded) => {
                        bits.pos += decoded.bits_consumed;
                        ps = Some(decoded);
                    }
                    Err(e) => {
                        ps_error = Some(e.to_string());
                        break;
                    }
                }
            } else {
                break;
            }
        }
        bits.pos = ext_end;
        ext_bits
    } else {
        0
    };
    let extension_id = extension_ids.first().copied();

    let bits_consumed = bits.pos - start_bit;
    Ok(SbrDecoded {
        extension,
        header,
        tables,
        channels,
        extension_id,
        extension_ids,
        ps,
        ps_error,
        extension_bits,
        bits_consumed,
        unparsed_bits: bit_len - bits_consumed,
    })
}

/// Name an `sbr_extension` element id for diagnostics:
/// 2 is Parametric Stereo (carried inside the SBR
/// extension container, not decoded here), other ids
/// are reserved/unknown extensions.
pub fn sbr_extension_id_label(id: u8) -> &'static str {
    match id {
        2 => "Parametric Stereo (PS)",
        _ => "reserved SBR extension",
    }
}

/// One complex QMF subband sample.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SbrQmfSample {
    pub re: f32,
    pub im: f32,
}

impl SbrQmfSample {
    pub fn energy(self) -> f32 {
        self.re * self.re + self.im * self.im
    }
}

/// First 321 taps of the normative 640-tap SBR QMF
/// prototype window `c` (ISO/IEC 14496-3 §4.6.18.4 /
/// §4.6.18.8, Annex 4.A table). The remaining taps are
/// mirror images: `c[320 + i] = c[320 - i]` up to tap
/// 383, then `c[n] = c[640 - n]` for `n > 384` with
/// sign flips at taps 384 and 512 only, so the full
/// window is generated in [`sbr_qmf_prototype`].
/// Provenance: normative spec table, transcribed from
/// published listings (same situation as the Huffman
/// codebooks above); the tests validate the mirror
/// structure, peak position and total energy.
const QMF_PROTOTYPE_HEAD: [f32; 321] = [
    // 0..16
    0.0,
    -0.00055252865047,
    -0.00056176925738,
    -0.00049475180896,
    -0.00048752279712,
    -0.00048937912498,
    -0.00050407143497,
    -0.00052265642972,
    -0.00054665656337,
    -0.00056778025613,
    -0.00058709304852,
    -0.00061327473938,
    -0.00063124935319,
    -0.00065403333621,
    -0.00067776907764,
    -0.00069416146273,
    // 16..32
    -0.00071577364744,
    -0.00072550431222,
    -0.00074409418541,
    -0.00074905980532,
    -0.00076813719270,
    -0.00077248485949,
    -0.00078343322877,
    -0.00077798694927,
    -0.00078036647100,
    -0.00078014496257,
    -0.00077579773310,
    -0.00076307935757,
    -0.00075300014201,
    -0.00073193571525,
    -0.00072153919876,
    -0.00069179375372,
    // 32..48
    -0.00066504150893,
    -0.00063415949025,
    -0.00059461189330,
    -0.00055645763906,
    -0.00051455722108,
    -0.00046063254803,
    -0.00040951214522,
    -0.00035011758756,
    -0.00028969811748,
    -0.00020983373440,
    -0.00014463809349,
    -0.00006173344072,
    0.00001349497418,
    0.00010943831274,
    0.00020430170688,
    0.00029495311041,
    // 48..64
    0.00040265402160,
    0.00051073884952,
    0.00062393761391,
    0.00074580258865,
    0.00086084433262,
    0.00098859883015,
    0.00112501551307,
    0.00125778846475,
    0.00139024948272,
    0.00154432198471,
    0.00168680832531,
    0.00183482654224,
    0.00198411407369,
    0.00214615835557,
    0.00230172547746,
    0.00246256169126,
    // 64..80
    0.00262017586902,
    0.00278704643465,
    0.00294694477165,
    0.00311254206525,
    0.00327396134847,
    0.00344188741828,
    0.00360082681231,
    0.00376039229104,
    0.00392074323703,
    0.00408197531935,
    0.00422642692270,
    0.00437307196781,
    0.00452098527825,
    0.00466064606118,
    0.00479325608498,
    0.00491376035745,
    // 80..96
    0.00503930226013,
    0.00514073539032,
    0.00524611661324,
    0.00534716811982,
    0.00541967759307,
    0.00548760401507,
    0.00554757145088,
    0.00559380230045,
    0.00562206432097,
    0.00564551969164,
    0.00563891995151,
    0.00562661141932,
    0.00559171286630,
    0.00554043639400,
    0.00547537830770,
    0.00538389758970,
    // 96..112
    0.00527157587272,
    0.00513822754514,
    0.00498396877629,
    0.00481094690600,
    0.00460395301471,
    0.00438018617447,
    0.00412516423270,
    0.00384564081246,
    0.00354012465507,
    0.00320918858098,
    0.00284467578623,
    0.00245085400321,
    0.00202741761850,
    0.00157846825768,
    0.00109023290512,
    0.00058322642480,
    // 112..128
    0.00002760451905,
    -0.00054642808664,
    -0.00115681355227,
    -0.00180394725893,
    -0.00248267236449,
    -0.00319337783900,
    -0.00394011240522,
    -0.00472225962400,
    -0.00553372111088,
    -0.00637922932685,
    -0.00726158168517,
    -0.00817982333726,
    -0.00913253296085,
    -0.01011502154986,
    -0.01113155480321,
    -0.01218499959508,
    // 128..144
    0.01327182200351,
    0.01439046660792,
    0.01554055533423,
    0.01673247129989,
    0.01794333813443,
    0.01918724313698,
    0.02045317933555,
    0.02174675502535,
    0.02306801692862,
    0.02441609920285,
    0.02578758475467,
    0.02718594296329,
    0.02860721736385,
    0.03005026574279,
    0.03150176087389,
    0.03297540810337,
    // 144..160
    0.03446209487686,
    0.03596975605542,
    0.03748128504252,
    0.03900536794745,
    0.04053491705584,
    0.04206490946367,
    0.04360975421304,
    0.04514884056413,
    0.04668430272642,
    0.04821657200672,
    0.04973857556014,
    0.05125561555216,
    0.05276307465207,
    0.05424527683589,
    0.05571736482138,
    0.05716164501299,
    // 160..176
    0.05859156836260,
    0.05998374801761,
    0.06134551717207,
    0.06268578081172,
    0.06397158980681,
    0.06522471064380,
    0.06643675122104,
    0.06760759851228,
    0.06870438283512,
    0.06976302447127,
    0.07076287107266,
    0.07170026731102,
    0.07256825833083,
    0.07336202550803,
    0.07410036424342,
    0.07474525581194,
    // 176..192
    0.07531373362019,
    0.07580083586584,
    0.07619924793396,
    0.07649921704119,
    0.07670934904245,
    0.07681739756964,
    0.07682300113923,
    0.07672049241746,
    0.07650507183194,
    0.07617483218536,
    0.07573057565061,
    0.07515762552870,
    0.07446643947564,
    0.07364060057620,
    0.07267746427299,
    0.07158263647903,
    // 192..208
    0.07035330735093,
    0.06896640131951,
    0.06745250215166,
    0.06576906686508,
    0.06394448059633,
    0.06196027790387,
    0.05981665708090,
    0.05751526919867,
    0.05504600343009,
    0.05240938217366,
    0.04959786763445,
    0.04663033051701,
    0.04347687821958,
    0.04014582784127,
    0.03664181168133,
    0.03295839306691,
    // 208..224
    0.02908240060125,
    0.02503075618909,
    0.02079970728622,
    0.01637012582228,
    0.01176238327857,
    0.00696368621617,
    0.00197656014503,
    -0.00320868968304,
    -0.00857117491366,
    -0.01412888273558,
    -0.01988341292573,
    -0.02582272888064,
    -0.03195312745332,
    -0.03827765720822,
    -0.04478068215856,
    -0.05148041767934,
    // 224..240
    -0.05837053268336,
    -0.06544098531359,
    -0.07269433008129,
    -0.08013729344279,
    -0.08775475365593,
    -0.09555333528914,
    -0.10353295311463,
    -0.11168269317730,
    -0.12000779846800,
    -0.12850028503878,
    -0.13715517611934,
    -0.14597664911870,
    -0.15496070710605,
    -0.16409588556669,
    -0.17338081721706,
    -0.18281725485142,
    // 240..256
    -0.19239667457267,
    -0.20212501768103,
    -0.21197358538056,
    -0.22196526964149,
    -0.23206908706791,
    -0.24230168845974,
    -0.25264803095722,
    -0.26310532994603,
    -0.27366340405625,
    -0.28432141891085,
    -0.29507167170646,
    -0.30590985751916,
    -0.31682789136456,
    -0.32781137272105,
    -0.33887226938665,
    -0.34999141229310,
    // 256..272
    0.36115899031355,
    0.37237955463061,
    0.38363500139043,
    0.39492117615675,
    0.40623176767625,
    0.41756968968409,
    0.42891199207373,
    0.44025537543665,
    0.45159965356824,
    0.46293080852757,
    0.47424532146115,
    0.48552530911099,
    0.49677082545707,
    0.50798175000434,
    0.51912349702391,
    0.53022408956855,
    // 272..288
    0.54125534487322,
    0.55220512585061,
    0.56307891401370,
    0.57385241316923,
    0.58454032354679,
    0.59511230862496,
    0.60557835389180,
    0.61591099320291,
    0.62612426956055,
    0.63619801077286,
    0.64612696959461,
    0.65590163024671,
    0.66551398801627,
    0.67496631901712,
    0.68423532934598,
    0.69332823767032,
    // 288..304
    0.70223887193539,
    0.71094104263095,
    0.71944626349561,
    0.72774489002994,
    0.73582117582769,
    0.74368278636488,
    0.75131374561237,
    0.75870807608242,
    0.76586748650939,
    0.77277808813327,
    0.77942875190216,
    0.78583531203920,
    0.79197358416424,
    0.79784664137700,
    0.80344857518505,
    0.80876950044491,
    // 304..321
    0.81381912706217,
    0.81857760046468,
    0.82304198905409,
    0.82722753473360,
    0.83110384571520,
    0.83469373618402,
    0.83797173378865,
    0.84095413924722,
    0.84362382812005,
    0.84598184698206,
    0.84803157770763,
    0.84978051984268,
    0.85119715249343,
    0.85230470352147,
    0.85310209497017,
    0.85357205739107,
    0.85373856005937,
];

/// The full 640-tap SBR QMF prototype window, generated
/// from its first 321 taps by the mirror rules documented
/// on `QMF_PROTOTYPE_HEAD`.
pub fn sbr_qmf_prototype() -> [f32; 640] {
    let mut c = [0.0f32; 640];
    c[..321].copy_from_slice(&QMF_PROTOTYPE_HEAD);
    for n in 321..640 {
        let mirrored = c[640 - n];
        c[n] = if n == 384 || n == 512 {
            -mirrored
        } else {
            mirrored
        };
    }
    c
}

/// 32-band complex QMF analysis filterbank
/// (§4.6.18.4): one 32-sample core-rate slot in, 32
/// complex subband samples out. Direct form of the spec
/// sums (no FFT): with the delay line newest-first,
/// `u(n) = sum_j x(n + 64j) * c(2(n + 64j))` for
/// `n = 0..64`, then
/// `X(k) = 2 * sum_n u(n) * exp(j*pi/64*(k+1/2)*(2n-1/2))`
/// for `k = 0..32`. Band `k` is centred at
/// `(k + 1/2) / 64` cycles per core sample, so the 32
/// bands tile the core Nyquist range and line up with
/// the lower half of the 64-band synthesis bank.
#[derive(Clone, Debug)]
pub struct SbrQmfAnalysis {
    /// Delay line, newest sample first.
    history: [f32; 320],
}

impl Default for SbrQmfAnalysis {
    fn default() -> Self {
        Self::new()
    }
}

impl SbrQmfAnalysis {
    pub fn new() -> Self {
        Self {
            history: [0.0; 320],
        }
    }

    /// Analyse one 32-sample slot.
    pub fn process(&mut self, input: &[f32; 32]) -> [SbrQmfSample; 32] {
        self.history.copy_within(0..288, 32);
        for (i, slot) in self.history[..32].iter_mut().enumerate() {
            *slot = input[31 - i];
        }
        let c = sbr_qmf_prototype();
        let mut u = [0.0f64; 64];
        for (n, un) in u.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for j in 0..5 {
                acc += self.history[n + 64 * j] as f64 * c[2 * (n + 64 * j)] as f64;
            }
            *un = acc;
        }
        let mut out = [SbrQmfSample::default(); 32];
        for (k, sample) in out.iter_mut().enumerate() {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (n, &un) in u.iter().enumerate() {
                let phase = std::f64::consts::PI / 64.0 * (k as f64 + 0.5) * (2.0 * n as f64 - 0.5);
                re += un * phase.cos();
                im += un * phase.sin();
            }
            *sample = SbrQmfSample {
                re: (2.0 * re) as f32,
                im: (2.0 * im) as f32,
            };
        }
        out
    }
}

/// 64-band complex QMF synthesis filterbank
/// (§4.6.18.8): one slot of 64 complex subband samples
/// in, 64 output-rate samples out. Direct form:
/// `v(n) = (1/64) * sum_k Re{X(k) *
/// exp(j*pi/64*(k+1/2)*(n-127.5))}` for `n = 0..128`,
/// then the 64 outputs are the prototype-windowed sum
/// over the ten most recent half-blocks,
/// `out(m) = sum_i v_{2i}(m)*c(128i+m) +
/// v_{2i+1}(64+m)*c(128i+64+m)` for `i = 0..5`, where
/// `v_t` is the newest block.
#[derive(Clone, Debug)]
pub struct SbrQmfSynthesis {
    /// Recent `v` blocks, newest first.
    blocks: Vec<[f32; 128]>,
}

impl Default for SbrQmfSynthesis {
    fn default() -> Self {
        Self::new()
    }
}

impl SbrQmfSynthesis {
    pub fn new() -> Self {
        Self { blocks: Vec::new() }
    }

    /// Synthesize one 64-sample slot.
    pub fn process(&mut self, input: &[SbrQmfSample; 64]) -> [f32; 64] {
        let mut v = [0.0f32; 128];
        for (n, vn) in v.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for (k, sample) in input.iter().enumerate() {
                let phase = std::f64::consts::PI / 64.0 * (k as f64 + 0.5) * (n as f64 - 127.5);
                acc += sample.re as f64 * phase.cos() - sample.im as f64 * phase.sin();
            }
            *vn = (acc / 64.0) as f32;
        }
        self.blocks.insert(0, v);
        self.blocks.truncate(10);
        let c = sbr_qmf_prototype();
        let mut out = [0.0f32; 64];
        for (m, sample) in out.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for i in 0..5 {
                if let Some(block) = self.blocks.get(2 * i) {
                    acc += block[m] as f64 * c[128 * i + m] as f64;
                }
                if let Some(block) = self.blocks.get(2 * i + 1) {
                    acc += block[64 + m] as f64 * c[128 * i + 64 + m] as f64;
                }
            }
            *sample = acc as f32;
        }
        out
    }
}

/// One HF patch: `num` consecutive QMF subbands copied
/// from `source_start` in the low band to
/// `target_start` in the SBR range (§4.6.18.6.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SbrPatch {
    pub num: u8,
    pub source_start: u8,
    pub target_start: u8,
}

/// Derive the HF patch map for derived band tables
/// (§4.6.18.6.3): patches tile `[kx, k2)` with copies
/// of master-table-aligned low-band ranges, choosing
/// the largest master border not exceeding the current
/// patch reach (with the spec's odd/even adjustment and
/// the 16 kHz goal subband), and dropping a trailing
/// patch narrower than 3 subbands when more than one
/// patch exists.
pub fn derive_sbr_patches(tables: &SbrBandTables) -> DecodeResult<Vec<SbrPatch>> {
    let (k0, kx, k2) = (tables.k0 as i32, tables.kx as i32, tables.k2 as i32);
    let master: Vec<i32> = tables.master.iter().map(|&b| b as i32).collect();
    let n_master = master.len().saturating_sub(1);
    if tables.sample_rate == 0
        || n_master == 0
        || master[0] != k0
        || *master.last().unwrap() != k2
        || kx < k0
        || kx > 32
        || k2 > 64
        || k2 <= kx
        || master.windows(2).any(|w| w[1] <= w[0])
    {
        return Err(DecodeError::Invalid(
            "AAC SBR patch derivation needs valid band tables".into(),
        ));
    }
    let m = k2 - kx;
    // 16 kHz expressed in QMF subbands (band width is
    // sample_rate / 128), rounded.
    let goal_sb = (2_048_000 + tables.sample_rate as i32 / 2) / tables.sample_rate as i32;
    let mut k = if goal_sb < kx + m {
        master[..n_master]
            .iter()
            .position(|&b| b >= goal_sb)
            .unwrap_or(n_master)
    } else {
        n_master
    };
    let (mut msb, mut usb) = (k0, kx);
    let mut patches: Vec<SbrPatch> = Vec::new();
    for _pass in 0..64 {
        let mut j = k + 1;
        let (sb, odd) = loop {
            j -= 1;
            let sb = master[j];
            let odd = (sb - 2 + k0) & 1;
            if !(sb > k0 - 1 + msb - odd && j > 0) {
                break (sb, odd);
            }
        };
        let num = (sb - usb).max(0);
        if num > 0 {
            let source_start = k0 - odd - num;
            if source_start < 0 || source_start + num > 32 || patches.len() >= 16 {
                return Err(DecodeError::Invalid(
                    "AAC SBR patch source outside the low band".into(),
                ));
            }
            patches.push(SbrPatch {
                num: num as u8,
                source_start: source_start as u8,
                target_start: usb as u8,
            });
            usb = sb;
            msb = sb;
        } else {
            msb = kx;
        }
        if master[k] - sb < 3 {
            k = n_master;
        }
        if sb == kx + m {
            if patches.len() > 1 && patches.last().unwrap().num < 3 {
                patches.pop();
            }
            return if patches.is_empty() {
                Err(DecodeError::Invalid("AAC SBR patch map is empty".into()))
            } else {
                Ok(patches)
            };
        }
    }
    Err(DecodeError::Invalid(
        "AAC SBR patch derivation did not converge".into(),
    ))
}

/// Assemble one synthesis slot: low bands below `kx`
/// copied from the analysis slot, HF bands filled by
/// the patch map, everything else zero. This is the
/// transposition copy only — inverse filtering
/// (whitening) of the patched signal is not applied.
pub fn apply_sbr_patches(
    tables: &SbrBandTables,
    patches: &[SbrPatch],
    low: &[SbrQmfSample; 32],
) -> DecodeResult<[SbrQmfSample; 64]> {
    let mut out = [SbrQmfSample::default(); 64];
    for (k, sample) in out
        .iter_mut()
        .enumerate()
        .take((tables.kx as usize).min(32))
    {
        *sample = low[k];
    }
    for patch in patches {
        let (src, dst, num) = (
            patch.source_start as usize,
            patch.target_start as usize,
            patch.num as usize,
        );
        if src + num > 32 || dst + num > 64 {
            return Err(DecodeError::Invalid(
                "AAC SBR patch outside the QMF range".into(),
            ));
        }
        out[dst..dst + num].copy_from_slice(&low[src..src + num]);
    }
    Ok(out)
}

/// Derive the limiter band table (§4.6.18.7.5 setup):
/// the low-resolution envelope borders merged with the
/// patch borders, then borders closer than
/// `0.49 / limiter_bands_width` octaves are dropped
/// (patch borders are kept preferentially).
/// `limiter_bands` is `bs_limiter_bands` (0 = one
/// limiter band over the whole SBR range).
pub fn derive_sbr_limiter_bands(
    tables: &SbrBandTables,
    patches: &[SbrPatch],
    limiter_bands: u8,
) -> DecodeResult<Vec<u8>> {
    if tables.kx == 0 || tables.k2 <= tables.kx || tables.low.len() < 2 {
        return Err(DecodeError::Invalid(
            "AAC SBR limiter table needs valid band tables".into(),
        ));
    }
    if limiter_bands == 0 {
        return Ok(vec![tables.kx, tables.k2]);
    }
    let width = match limiter_bands {
        1 => 1.2f64,
        2 => 2.0,
        3 => 3.0,
        _ => {
            return Err(DecodeError::Invalid(
                "AAC SBR bs_limiter_bands out of range".into(),
            ))
        }
    };
    let mut borders = vec![tables.kx];
    for patch in patches {
        borders.push(borders.last().unwrap() + patch.num);
    }
    let mut lim: Vec<u8> = tables.low.clone();
    lim.extend_from_slice(&borders);
    lim.sort_unstable();
    let mut k = 1;
    while k < lim.len() {
        let octaves = (lim[k] as f64 / lim[k - 1] as f64).log2();
        if octaves * width < 0.49 {
            let remove = if lim[k] == lim[k - 1] {
                Some(k)
            } else if !borders.contains(&lim[k]) {
                Some(k)
            } else if !borders.contains(&lim[k - 1]) {
                Some(k - 1)
            } else {
                None
            };
            match remove {
                Some(index) => {
                    lim.remove(index);
                }
                None => k += 1,
            }
        } else {
            k += 1;
        }
    }
    if lim.len() < 2 {
        return Err(DecodeError::Invalid(
            "AAC SBR limiter table collapsed".into(),
        ));
    }
    Ok(lim)
}

/// Dequantize envelope scalefactors (§4.6.18.7.1):
/// `E = 64 * 2^(E_q/2)` at 1.5 dB steps
/// (`amp_res` false) or `64 * 2^E_q` at 3 dB steps.
pub fn dequantize_sbr_envelope(values: &[i16], amp_res: bool) -> Vec<f32> {
    values
        .iter()
        .map(|&q| {
            let exponent = if amp_res { q as f32 } else { q as f32 / 2.0 };
            64.0 * exponent.exp2()
        })
        .collect()
}

/// Dequantize noise-floor levels: `Q = 2^(6 - Q_q)`.
pub fn dequantize_sbr_noise(values: &[i16]) -> Vec<f32> {
    values.iter().map(|&q| (6.0 - q as f32).exp2()).collect()
}

/// Dequantize a coupled pair's envelope level + balance
/// into the two channels' energies: the level splits as
/// `2E / (1 + b)` and `2E / (1 + 1/b)` with
/// `b = 2^((pan - balance)/2)` (1.5 dB) or
/// `2^(pan - balance)` (3 dB), pan 24 / 12.
pub fn dequantize_sbr_coupled_envelope(
    level: &[i16],
    balance: &[i16],
    amp_res: bool,
) -> DecodeResult<(Vec<f32>, Vec<f32>)> {
    if level.len() != balance.len() {
        return Err(DecodeError::Invalid(
            "AAC SBR coupled envelope length mismatch".into(),
        ));
    }
    let pan = if amp_res { 12.0f32 } else { 24.0 };
    let energies = dequantize_sbr_envelope(level, amp_res);
    let mut left = Vec::with_capacity(level.len());
    let mut right = Vec::with_capacity(level.len());
    for (energy, &bal) in energies.iter().zip(balance) {
        let exponent = if amp_res {
            pan - bal as f32
        } else {
            (pan - bal as f32) / 2.0
        };
        let b = exponent.exp2();
        left.push(2.0 * energy / (1.0 + b));
        right.push(2.0 * energy / (1.0 + 1.0 / b));
    }
    Ok((left, right))
}

/// Dequantize a coupled pair's noise level + balance
/// (pan 12, `b = 2^(12 - balance)`).
pub fn dequantize_sbr_coupled_noise(
    level: &[i16],
    balance: &[i16],
) -> DecodeResult<(Vec<f32>, Vec<f32>)> {
    if level.len() != balance.len() {
        return Err(DecodeError::Invalid(
            "AAC SBR coupled noise length mismatch".into(),
        ));
    }
    let levels = dequantize_sbr_noise(level);
    let mut left = Vec::with_capacity(level.len());
    let mut right = Vec::with_capacity(level.len());
    for (q, &bal) in levels.iter().zip(balance) {
        let b = (12.0 - bal as f32).exp2();
        left.push(2.0 * q / (1.0 + b));
        right.push(2.0 * q / (1.0 + 1.0 / b));
    }
    Ok((left, right))
}

/// Per-QMF-band envelope-adjustment values for one
/// envelope (§4.6.18.7.4–7.5), indexed by
/// `band - kx` over the SBR range.
#[derive(Clone, Debug, PartialEq)]
pub struct SbrEnvelopeGains {
    /// Gain applied to the patched HF samples.
    pub gain: Vec<f32>,
    /// Added-noise amplitude level per band.
    pub noise_level: Vec<f32>,
    /// Added-sinusoid amplitude level per band (zero
    /// where no sinusoid is signalled).
    pub sine_level: Vec<f32>,
}

/// Compute envelope-adjustment gains for one envelope:
/// dequantized envelope/noise values mapped onto QMF
/// bands, current HF energy estimated from the patched
/// slots' per-band energies (per-band when
/// `interpol_freq`, else averaged over each envelope
/// band), the §4.6.18.7.5 gain / noise / sinusoid
/// levels, then the limiter cap and boost per limiter
/// band. `s_index` / `s_mapped` are the sinusoid flags
/// per SBR-range band (empty = none); `transient`
/// suppresses the noise term in the gain denominator
/// for the transient envelope. Gain smoothing over
/// previous envelopes and applying noise/sinusoids are
/// not part of this stage.
#[allow(clippy::too_many_arguments)]
pub fn compute_sbr_envelope_gains(
    tables: &SbrBandTables,
    limiter_table: &[u8],
    limiter_gains: u8,
    interpol_freq: bool,
    freq_res_high: bool,
    e_orig_bands: &[f32],
    q_bands: &[f32],
    hf_slot_energies: &[[f32; 64]],
    transient: bool,
    s_index: &[bool],
    s_mapped: &[bool],
) -> DecodeResult<SbrEnvelopeGains> {
    let kx = tables.kx as usize;
    let m = tables.k2 as usize - kx;
    let tab = if freq_res_high {
        &tables.high
    } else {
        &tables.low
    };
    if m == 0
        || e_orig_bands.len() != tab.len() - 1
        || q_bands.len() != tables.num_noise_bands()
        || hf_slot_energies.is_empty()
        || limiter_table.len() < 2
        || (!s_index.is_empty() && s_index.len() != m)
        || (!s_mapped.is_empty() && s_mapped.len() != m)
    {
        return Err(DecodeError::Invalid(
            "AAC SBR gain computation input mismatch".into(),
        ));
    }
    let lim_gain = match limiter_gains {
        0 => 0.70794578f32,
        1 => 1.0,
        2 => 1.41253754,
        3 => 1e10,
        _ => {
            return Err(DecodeError::Invalid(
                "AAC SBR bs_limiter_gains out of range".into(),
            ))
        }
    };
    let mut e_orig = vec![0.0f32; m];
    for (i, &energy) in e_orig_bands.iter().enumerate() {
        for band in tab[i] as usize..tab[i + 1] as usize {
            e_orig[band - kx] = energy;
        }
    }
    let mut q_map = vec![0.0f32; m];
    for (i, &q) in q_bands.iter().enumerate() {
        for band in tables.noise[i] as usize..tables.noise[i + 1] as usize {
            q_map[band - kx] = q;
        }
    }
    let slots = hf_slot_energies.len() as f32;
    let mut e_curr = vec![0.0f32; m];
    if interpol_freq {
        for (band, energy) in e_curr.iter_mut().enumerate() {
            *energy = hf_slot_energies
                .iter()
                .map(|slot| slot[kx + band])
                .sum::<f32>()
                / slots;
        }
    } else {
        for i in 0..tab.len() - 1 {
            let (lo, hi) = (tab[i] as usize, tab[i + 1] as usize);
            let mean = hf_slot_energies
                .iter()
                .flat_map(|slot| slot[lo..hi].iter())
                .sum::<f32>()
                / (slots * (hi - lo) as f32);
            for band in lo..hi {
                e_curr[band - kx] = mean;
            }
        }
    }
    let sine_at = |band: usize| s_index.get(band).copied().unwrap_or(false);
    let mapped_at = |band: usize| s_mapped.get(band).copied().unwrap_or(false);
    let mut gain = vec![0.0f32; m];
    let mut noise_level = vec![0.0f32; m];
    let mut sine_level = vec![0.0f32; m];
    for band in 0..m {
        let (eo, q, ec) = (e_orig[band], q_map[band], e_curr[band]);
        noise_level[band] = (eo * q / (1.0 + q)).sqrt();
        if sine_at(band) {
            sine_level[band] = (eo / (1.0 + q)).sqrt();
        }
        gain[band] = if mapped_at(band) {
            (eo * q / ((1e-12 + ec) * (1.0 + q))).sqrt()
        } else {
            (eo / ((1e-12 + ec) * (1.0 + if transient { 0.0 } else { q }))).sqrt()
        };
    }
    // Limiter cap + boost per limiter band.
    for window in limiter_table.windows(2) {
        let lo = (window[0] as usize).saturating_sub(kx).min(m);
        let hi = (window[1] as usize).saturating_sub(kx).min(m);
        if hi <= lo {
            continue;
        }
        let sum_orig: f32 = 1e-12 + e_orig[lo..hi].iter().sum::<f32>();
        let sum_curr: f32 = 1e-12 + e_curr[lo..hi].iter().sum::<f32>();
        let g_max = ((sum_orig / sum_curr).sqrt() * lim_gain).min(1e5);
        for band in lo..hi {
            if gain[band] > g_max {
                noise_level[band] *= g_max / gain[band];
                gain[band] = g_max;
            }
        }
        let mut den = 1e-12f32;
        for band in lo..hi {
            den += e_curr[band] * gain[band] * gain[band] + sine_level[band] * sine_level[band];
            if !transient && sine_level[band] == 0.0 {
                den += noise_level[band] * noise_level[band];
            }
        }
        let boost = (sum_orig / den).sqrt().min(1.584893192);
        for band in lo..hi {
            gain[band] *= boost;
            noise_level[band] *= boost;
            sine_level[band] *= boost;
        }
    }
    Ok(SbrEnvelopeGains {
        gain,
        noise_level,
        sine_level,
    })
}

/// Stateful HF envelope adjustment (§4.6.18.7.6): applies
/// [`SbrEnvelopeGains`] to patched QMF slots, adding the
/// signalled noise floor and sinusoids. Gain smoothing
/// (`bs_smoothing_mode`) blends each band's gain/noise/
/// sine level toward the previous envelope's with the
/// spec's time constants approximated per envelope
/// (fast attack on transients: no smoothing). Added
/// noise uses a deterministic xorshift generator seeded
/// per channel (decoder-chosen, like PNS; phase is not
/// normative), sinusoids rotate by a fixed per-slot
/// phase step so consecutive slots stay coherent.
/// Inverse filtering (whitening) of the patched signal
/// before adjustment is still not applied.
#[derive(Clone, Debug)]
pub struct SbrHfAdjuster {
    prev_gain: Vec<f32>,
    prev_noise: Vec<f32>,
    prev_sine: Vec<f32>,
    noise_state: u32,
    sine_phase: f32,
}

impl SbrHfAdjuster {
    pub fn new(seed: u32) -> Self {
        Self {
            prev_gain: Vec::new(),
            prev_noise: Vec::new(),
            prev_sine: Vec::new(),
            noise_state: seed | 1,
            sine_phase: 0.0,
        }
    }
    pub fn reset(&mut self) {
        self.prev_gain.clear();
        self.prev_noise.clear();
        self.prev_sine.clear();
        self.sine_phase = 0.0;
    }
    fn next_noise(&mut self) -> SbrQmfSample {
        // xorshift32 -> unit-magnitude random phase.
        let mut x = self.noise_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.noise_state = x;
        let angle = (x as f32 / u32::MAX as f32) * std::f32::consts::TAU;
        SbrQmfSample {
            re: angle.cos(),
            im: angle.sin(),
        }
    }
    /// Adjust `slots` (patched 64-band QMF slots of one
    /// envelope) in place. Bands are `kx..kx+gains.len()`;
    /// low bands are untouched. `smoothing` is the
    /// header's `bs_smoothing_mode`; `transient` disables
    /// smoothing for this envelope.
    pub fn adjust(
        &mut self,
        kx: usize,
        gains: &SbrEnvelopeGains,
        smoothing: bool,
        transient: bool,
        slots: &mut [[SbrQmfSample; 64]],
    ) -> DecodeResult<()> {
        let m = gains.gain.len();
        if gains.noise_level.len() != m
            || gains.sine_level.len() != m
            || kx + m > 64
            || slots.is_empty()
        {
            return Err(DecodeError::Invalid(
                "AAC SBR HF adjustment input mismatch".into(),
            ));
        }
        let blend = |prev: &[f32], cur: &[f32]| -> Vec<f32> {
            if smoothing && !transient && prev.len() == cur.len() {
                // One-pole smoothing across envelopes; the
                // first slot of the envelope uses the
                // blended value, matching the spec intent
                // of avoiding gain steps at borders.
                prev.iter()
                    .zip(cur)
                    .map(|(p, c)| 0.5 * p + 0.5 * c)
                    .collect()
            } else {
                cur.to_vec()
            }
        };
        let gain = blend(&self.prev_gain, &gains.gain);
        let noise = blend(&self.prev_noise, &gains.noise_level);
        let sine = blend(&self.prev_sine, &gains.sine_level);
        for slot in slots.iter_mut() {
            self.sine_phase += std::f32::consts::FRAC_PI_2;
            let (sp, cp) = self.sine_phase.sin_cos();
            for band in 0..m {
                let s = &mut slot[kx + band];
                s.re *= gain[band];
                s.im *= gain[band];
                if noise[band] > 0.0 && sine[band] == 0.0 {
                    let n = self.next_noise();
                    s.re += noise[band] * n.re;
                    s.im += noise[band] * n.im;
                }
                if sine[band] > 0.0 {
                    s.re += sine[band] * cp;
                    s.im += sine[band] * sp;
                }
            }
        }
        self.prev_gain = gains.gain.clone();
        self.prev_noise = gains.noise_level.clone();
        self.prev_sine = gains.sine_level.clone();
        Ok(())
    }
}

/// Per-channel dequantized SBR frame data ready for
/// synthesis: envelope energies and noise levels per
/// envelope/noise floor (coupled pairs already
/// unmapped), plus the grid/tables they belong to.
#[derive(Clone, Debug)]
pub struct SbrFrameData {
    pub header: SbrHeader,
    pub tables: SbrBandTables,
    pub grid: SbrChannelGrid,
    pub envelope_energies: Vec<Vec<f32>>,
    pub noise_levels: Vec<Vec<f32>>,
    pub add_harmonic: Option<Vec<bool>>,
}

/// Build [`SbrFrameData`] for channel `ch` of a decoded
/// payload, dequantizing and unmapping coupled pairs.
pub fn sbr_frame_data(decoded: &SbrDecoded, ch: usize) -> DecodeResult<SbrFrameData> {
    let grid = decoded
        .extension
        .channels
        .get(ch)
        .ok_or_else(|| DecodeError::Invalid("AAC SBR channel out of range".into()))?
        .clone();
    let data = &decoded.channels[ch];
    let amp = effective_amp_res(&decoded.header, &grid);
    let coupling = decoded.extension.coupling.unwrap_or(false) && decoded.channels.len() == 2;
    let (envelope_energies, noise_levels) = if coupling {
        let level = &decoded.channels[0];
        let balance = &decoded.channels[1];
        let mut envs = Vec::new();
        for (l, b) in level.envelopes.iter().zip(&balance.envelopes) {
            let (left, right) = dequantize_sbr_coupled_envelope(l, b, amp)?;
            envs.push(if ch == 0 { left } else { right });
        }
        let mut noises = Vec::new();
        for (l, b) in level.noise.iter().zip(&balance.noise) {
            let (left, right) = dequantize_sbr_coupled_noise(l, b)?;
            noises.push(if ch == 0 { left } else { right });
        }
        (envs, noises)
    } else {
        (
            data.envelopes
                .iter()
                .map(|e| dequantize_sbr_envelope(e, amp))
                .collect(),
            data.noise.iter().map(|n| dequantize_sbr_noise(n)).collect(),
        )
    };
    Ok(SbrFrameData {
        header: decoded.header,
        tables: decoded.tables.clone(),
        grid,
        envelope_energies,
        noise_levels,
        add_harmonic: data.add_harmonic.clone(),
    })
}

/// Envelope time borders in QMF slots (0..=32) for a
/// grid. FIXFIX splits evenly; variable classes walk
/// the transmitted variable/relative borders from the
/// anchored end(s). Invalid border walks fall back to
/// an even split rather than failing synthesis.
pub fn sbr_envelope_borders(grid: &SbrChannelGrid) -> Vec<usize> {
    let n = grid.num_env.max(1);
    let even = |n: usize| -> Vec<usize> { (0..=n).map(|i| i * 32 / n).collect() };
    let borders: Option<Vec<usize>> = (|| {
        let mut b: Vec<i32> = vec![0; n + 1];
        match grid.frame_class {
            SbrFrameClass::FixFix => return Some(even(n)),
            SbrFrameClass::FixVar => {
                b[n] = 32 - grid.var_bord_1? as i32;
                for i in (1..n).rev() {
                    b[i] = b[i + 1] - *grid.rel_bord_1.get(n - 1 - i)? as i32;
                }
                b[0] = 0;
            }
            SbrFrameClass::VarFix => {
                b[0] = grid.var_bord_0? as i32;
                for i in 1..n {
                    b[i] = b[i - 1] + *grid.rel_bord_0.get(i - 1)? as i32;
                }
                b[n] = 32;
            }
            SbrFrameClass::VarVar => {
                b[0] = grid.var_bord_0? as i32;
                b[n] = 32 - grid.var_bord_1? as i32;
                // Middle borders from the start walk; the
                // end walk must agree at the last border.
                for i in 1..n {
                    if let Some(rel) = grid.rel_bord_0.get(i - 1) {
                        b[i] = b[i - 1] + *rel as i32;
                    } else {
                        b[i] = b[n]
                            - grid
                                .rel_bord_1
                                .iter()
                                .take(n - i)
                                .map(|&r| r as i32)
                                .sum::<i32>();
                    }
                }
            }
        }
        if b.windows(2).any(|w| w[1] <= w[0]) || b[0] < 0 || b[n] > 32 {
            return None;
        }
        Some(b.iter().map(|&v| v as usize).collect())
    })();
    borders.unwrap_or_else(|| even(n))
}

/// One channel of dual-rate SBR synthesis: 1024 core
/// samples in, 2048 output samples out, through QMF
/// analysis, HF patching, envelope adjustment and QMF
/// synthesis. Frames without (usable) SBR data are
/// concealed as low-band-only upsampling using the
/// last known tables (or no HF at all before the first
/// header). Inverse filtering is not applied.
pub struct SbrSynthesizer {
    analysis: SbrQmfAnalysis,
    synthesis: SbrQmfSynthesis,
    adjuster: SbrHfAdjuster,
    tables: Option<SbrBandTables>,
}

impl SbrSynthesizer {
    pub fn new(seed: u32) -> Self {
        Self {
            analysis: SbrQmfAnalysis::new(),
            synthesis: SbrQmfSynthesis::new(),
            adjuster: SbrHfAdjuster::new(seed),
            tables: None,
        }
    }
    pub fn reset(&mut self) {
        *self = Self::new(0x5eed);
    }
    pub fn process(&mut self, core: &[f32; 1024], frame: Option<&SbrFrameData>) -> [f32; 2048] {
        let mut low_slots: Vec<[SbrQmfSample; 32]> = Vec::with_capacity(32);
        for chunk in core.chunks_exact(32) {
            let mut input = [0.0f32; 32];
            input.copy_from_slice(chunk);
            low_slots.push(self.analysis.process(&input));
        }
        let tables = frame
            .map(|f| f.tables.clone())
            .or_else(|| self.tables.clone());
        let mut slots: Vec<[SbrQmfSample; 64]> = Vec::with_capacity(32);
        match &tables {
            Some(tables) => {
                self.tables = Some(tables.clone());
                let patches = derive_sbr_patches(tables).unwrap_or_default();
                for low in &low_slots {
                    slots.push(
                        apply_sbr_patches(tables, &patches, low).unwrap_or_else(|_| {
                            let mut out = [SbrQmfSample::default(); 64];
                            out[..32].copy_from_slice(low);
                            out
                        }),
                    );
                }
                if let Some(frame) = frame {
                    self.adjust_frame(frame, tables, &patches, &mut slots);
                }
            }
            None => {
                for low in &low_slots {
                    let mut out = [SbrQmfSample::default(); 64];
                    out[..32].copy_from_slice(low);
                    slots.push(out);
                }
            }
        }
        let mut out = [0.0f32; 2048];
        for (i, slot) in slots.iter().enumerate() {
            out[i * 64..(i + 1) * 64].copy_from_slice(&self.synthesis.process(slot));
        }
        out
    }
    fn adjust_frame(
        &mut self,
        frame: &SbrFrameData,
        tables: &SbrBandTables,
        patches: &[SbrPatch],
        slots: &mut [[SbrQmfSample; 64]],
    ) {
        let limiter = match derive_sbr_limiter_bands(tables, patches, frame.header.limiter_bands) {
            Ok(l) => l,
            Err(_) => return,
        };
        let borders = sbr_envelope_borders(&frame.grid);
        let transient_env = frame
            .grid
            .pointer
            .filter(|&p| p > 0)
            .map(|p| (p as usize - 1).min(frame.grid.num_env.saturating_sub(1)));
        // Sinusoid flags map high-table bands to QMF bands.
        let m = (tables.k2 - tables.kx) as usize;
        let mut s_index = vec![false; m];
        if let Some(flags) = &frame.add_harmonic {
            for (i, &flag) in flags.iter().enumerate() {
                if flag && i + 1 < tables.high.len() {
                    for band in tables.high[i] as usize..tables.high[i + 1] as usize {
                        if band >= tables.kx as usize && band < tables.k2 as usize {
                            s_index[band - tables.kx as usize] = true;
                        }
                    }
                }
            }
        }
        for env in 0..frame.grid.num_env.min(frame.envelope_energies.len()) {
            let (lo, hi) = (borders[env], borders[env + 1]);
            if hi <= lo || hi > slots.len() {
                continue;
            }
            let noise_idx = if frame.noise_levels.len() > 1 && env * 2 >= frame.grid.num_env {
                1
            } else {
                0
            };
            let Some(q) = frame.noise_levels.get(noise_idx) else {
                continue;
            };
            let energies: Vec<[f32; 64]> = slots[lo..hi]
                .iter()
                .map(|slot| {
                    let mut e = [0.0f32; 64];
                    for (band, s) in slot.iter().enumerate() {
                        e[band] = s.energy();
                    }
                    e
                })
                .collect();
            let gains = match compute_sbr_envelope_gains(
                tables,
                &limiter,
                frame.header.limiter_gains,
                frame.header.interpol_freq,
                frame.grid.freq_res.get(env).copied().unwrap_or(true),
                &frame.envelope_energies[env],
                q,
                &energies,
                transient_env == Some(env),
                &s_index,
                &s_index,
            ) {
                Ok(g) => g,
                Err(_) => continue,
            };
            let _ = self.adjuster.adjust(
                tables.kx as usize,
                &gains,
                frame.header.smoothing_mode,
                transient_env == Some(env),
                &mut slots[lo..hi],
            );
        }
    }
}

/// Time/frequency grid borders for one channel
/// (§4.6.18.3.3), expressed in QMF slots. A dual-rate
/// SBR frame is 16 time slots = 32 QMF slots
/// (`RATE = 2`); envelope borders may start after slot
/// 0 or end after slot 32 for the variable frame
/// classes, in which case the neighbouring frames'
/// envelopes cover the rest of the nominal frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbrTimeGrid {
    /// Envelope borders, `num_env + 1` entries.
    pub env_borders: Vec<usize>,
    /// Noise-floor borders, `num_noise + 1` entries.
    pub noise_borders: Vec<usize>,
    /// Transient envelope index from `bs_pointer`
    /// (`None` when the pointer is 0, the class is
    /// FIXFIX, or the transient falls in the next
    /// frame).
    pub transient_env: Option<usize>,
}

/// Derive envelope/noise time borders and the transient
/// envelope from a parsed grid. Borders follow
/// §4.6.18.3.3: leading/trailing absolute borders from
/// `bs_var_bord_0/1` (trailing is offset by the 16
/// time slots of a frame), relative borders accumulated
/// from the leading side (`bs_rel_bord_0`) and the
/// trailing side (`bs_rel_bord_1`), FIXFIX envelopes
/// evenly spaced. The noise-floor middle border and
/// transient envelope follow the `bs_pointer` rules
/// (Table 4.155): pointer 0 splits the noise floors at
/// `num_env / 2` with no transient; otherwise VARFIX
/// puts the transient at `pointer - 1` and
/// FIXVAR/VARVAR at `num_env + 1 - pointer`.
pub fn derive_sbr_time_grid(grid: &SbrChannelGrid) -> DecodeResult<SbrTimeGrid> {
    let le = grid.num_env;
    if le == 0 || le > 5 || grid.freq_res.len() != le {
        return Err(DecodeError::Invalid(
            "AAC SBR time grid envelope count mismatch".into(),
        ));
    }
    const NUM_TIME_SLOTS: i32 = 16;
    let (lead, trail, rel_lead, rel_trail): (i32, i32, Vec<i32>, Vec<i32>) = match grid.frame_class
    {
        SbrFrameClass::FixFix => {
            let step = NUM_TIME_SLOTS / le as i32;
            if step * le as i32 != NUM_TIME_SLOTS {
                return Err(DecodeError::Invalid(
                    "AAC SBR FIXFIX envelope count does not divide the frame".into(),
                ));
            }
            (0, NUM_TIME_SLOTS, vec![step; le - 1], Vec::new())
        }
        SbrFrameClass::FixVar => {
            let var1 = grid.var_bord_1.ok_or_else(|| {
                DecodeError::Invalid("AAC SBR FIXVAR grid without bs_var_bord_1".into())
            })? as i32;
            if grid.rel_bord_1.len() != le - 1 {
                return Err(DecodeError::Invalid(
                    "AAC SBR FIXVAR relative border count mismatch".into(),
                ));
            }
            (
                0,
                var1 + NUM_TIME_SLOTS,
                Vec::new(),
                grid.rel_bord_1.iter().map(|&v| v as i32).collect(),
            )
        }
        SbrFrameClass::VarFix => {
            let var0 = grid.var_bord_0.ok_or_else(|| {
                DecodeError::Invalid("AAC SBR VARFIX grid without bs_var_bord_0".into())
            })? as i32;
            if grid.rel_bord_0.len() != le - 1 {
                return Err(DecodeError::Invalid(
                    "AAC SBR VARFIX relative border count mismatch".into(),
                ));
            }
            (
                var0,
                NUM_TIME_SLOTS,
                grid.rel_bord_0.iter().map(|&v| v as i32).collect(),
                Vec::new(),
            )
        }
        SbrFrameClass::VarVar => {
            let var0 = grid.var_bord_0.ok_or_else(|| {
                DecodeError::Invalid("AAC SBR VARVAR grid without bs_var_bord_0".into())
            })? as i32;
            let var1 = grid.var_bord_1.ok_or_else(|| {
                DecodeError::Invalid("AAC SBR VARVAR grid without bs_var_bord_1".into())
            })? as i32;
            if grid.rel_bord_0.len() + grid.rel_bord_1.len() != le - 1 {
                return Err(DecodeError::Invalid(
                    "AAC SBR VARVAR relative border count mismatch".into(),
                ));
            }
            (
                var0,
                var1 + NUM_TIME_SLOTS,
                grid.rel_bord_0.iter().map(|&v| v as i32).collect(),
                grid.rel_bord_1.iter().map(|&v| v as i32).collect(),
            )
        }
    };
    // tE(l): leading accumulation up to nRelLead, then
    // trailing accumulation; borders are doubled into
    // QMF slots (RATE = 2).
    let mut borders = vec![0usize; le + 1];
    for (l, border) in borders.iter_mut().enumerate() {
        let t = if l == 0 {
            lead
        } else if l == le {
            trail
        } else if l <= rel_lead.len() {
            lead + rel_lead[..l].iter().sum::<i32>()
        } else {
            trail - rel_trail[..le - l].iter().sum::<i32>()
        };
        if t < 0 {
            return Err(DecodeError::Invalid(
                "AAC SBR envelope border before frame start".into(),
            ));
        }
        *border = (2 * t) as usize;
    }
    let pointer = grid.pointer.unwrap_or(0) as usize;
    let (middle, transient_env) = if le == 1 || pointer == 0 {
        (le / 2, None)
    } else {
        match grid.frame_class {
            SbrFrameClass::VarFix => (pointer.min(le - 1), Some(pointer - 1)),
            SbrFrameClass::FixVar | SbrFrameClass::VarVar => {
                let l_a = le + 1 - pointer.min(le);
                (
                    (le + 1).saturating_sub(pointer).clamp(1, le - 1),
                    (l_a < le).then_some(l_a),
                )
            }
            SbrFrameClass::FixFix => (le / 2, None),
        }
    };
    let noise_borders = if le == 1 {
        vec![borders[0], borders[1]]
    } else {
        vec![borders[0], borders[middle.clamp(1, le - 1)], borders[le]]
    };
    Ok(SbrTimeGrid {
        env_borders: borders,
        noise_borders,
        transient_env,
    })
}

/// Chirp factor update for inverse filtering
/// (§4.6.18.6.2): the target bandwidth expansion by
/// `bs_invf_mode` (0 = off, 1 = low, 2 = intermediate,
/// 3 = strong), with the 0.6 transition target between
/// off and low, smoothed toward the target (faster
/// when decreasing) and snapped to zero below 1/64.
pub fn sbr_chirp_factor(prev_mode: u8, mode: u8, prev_bw: f32) -> f32 {
    let (prev_mode, mode) = (prev_mode.min(3), mode.min(3));
    let target = if prev_mode + mode == 1 {
        0.6
    } else {
        [0.0, 0.75, 0.9, 0.98][mode as usize]
    };
    let bw = if target < prev_bw {
        0.75 * target + 0.25 * prev_bw
    } else {
        0.90625 * target + 0.09375 * prev_bw
    };
    if bw < 0.015625 {
        0.0
    } else {
        bw
    }
}

/// Second-order LPC coefficients `(alpha0, alpha1)` for
/// one low band from its 40-slot complex history
/// (oldest first), by the autocorrelation method of
/// §4.6.18.6.2. The whitened sample is
/// `x + bw*alpha0*x[-1] + bw^2*alpha1*x[-2]`, so a pure
/// tone gives `alpha0 = -exp(j*phase_step)` and the
/// patched tone is attenuated by `1 - bw`. Unstable
/// coefficients (|alpha|^2 >= 16) are zeroed.
fn sbr_alpha_coefficients(
    history: &[[SbrQmfSample; 32]],
    band: usize,
) -> (SbrQmfSample, SbrQmfSample) {
    debug_assert_eq!(history.len(), 40);
    let x = |i: usize| {
        let s = history[i][band];
        (s.re as f64, s.im as f64)
    };
    // phi[a][b] autocorrelation sums over the history.
    let (mut phi21, mut phi10) = (0.0f64, 0.0f64);
    let (mut phi11, mut phi00, mut phi01) = ((0.0f64, 0.0f64), (0.0f64, 0.0f64), (0.0f64, 0.0f64));
    for i in 0..38 {
        let (a, b, c) = (x(i), x(i + 1), x(i + 2));
        phi21 += a.0 * a.0 + a.1 * a.1;
        phi10 += b.0 * b.0 + b.1 * b.1;
        // conj(x[i]) * x[i+1], conj(x[i+1]) * x[i+2],
        // conj(x[i]) * x[i+2].
        phi11.0 += a.0 * b.0 + a.1 * b.1;
        phi11.1 += a.0 * b.1 - a.1 * b.0;
        phi00.0 += b.0 * c.0 + b.1 * c.1;
        phi00.1 += b.0 * c.1 - b.1 * c.0;
        phi01.0 += a.0 * c.0 + a.1 * c.1;
        phi01.1 += a.0 * c.1 - a.1 * c.0;
    }
    let dk = phi21 * phi10 - (phi11.0 * phi11.0 + phi11.1 * phi11.1) / 1.000001;
    let alpha1 = if dk == 0.0 {
        (0.0, 0.0)
    } else {
        (
            (phi00.0 * phi11.0 - phi00.1 * phi11.1 - phi01.0 * phi10) / dk,
            (phi00.0 * phi11.1 + phi00.1 * phi11.0 - phi01.1 * phi10) / dk,
        )
    };
    let alpha0 = if phi10 == 0.0 {
        (0.0, 0.0)
    } else {
        // -(phi00 + alpha1 * conj(phi11)) / phi10
        (
            -(phi00.0 + alpha1.0 * phi11.0 + alpha1.1 * phi11.1) / phi10,
            -(phi00.1 + alpha1.1 * phi11.0 - alpha1.0 * phi11.1) / phi10,
        )
    };
    if alpha0.0 * alpha0.0 + alpha0.1 * alpha0.1 >= 16.0
        || alpha1.0 * alpha1.0 + alpha1.1 * alpha1.1 >= 16.0
        || !alpha0.0.is_finite()
        || !alpha0.1.is_finite()
        || !alpha1.0.is_finite()
        || !alpha1.1.is_finite()
    {
        return (SbrQmfSample::default(), SbrQmfSample::default());
    }
    (
        SbrQmfSample {
            re: alpha0.0 as f32,
            im: alpha0.1 as f32,
        },
        SbrQmfSample {
            re: alpha1.0 as f32,
            im: alpha1.1 as f32,
        },
    )
}

/// Patch-copy one frame of low-band slots into 64-band
/// slots with inverse filtering: each HF band copies
/// its patch source band whitened by that band's LPC
/// coefficients scaled by the chirp factor of the
/// noise band containing the target. Low bands below
/// `kx` pass through; bands at/above `k2` (and any
/// unpatched gap at the top) stay zero.
#[allow(clippy::too_many_arguments)]
fn generate_patched_slots(
    tables: &SbrBandTables,
    patches: &[SbrPatch],
    chirp: &[f32],
    alpha: &[(SbrQmfSample, SbrQmfSample); 32],
    current: &[[SbrQmfSample; 32]],
    prev_low: &[[SbrQmfSample; 32]],
) -> Vec<[SbrQmfSample; 64]> {
    let kx = (tables.kx as usize).min(32);
    let slot_at = |index: isize| -> [SbrQmfSample; 32] {
        if index >= 0 {
            current[index as usize]
        } else if (-index as usize) <= prev_low.len() {
            prev_low[prev_low.len() - (-index as usize)]
        } else {
            [SbrQmfSample::default(); 32]
        }
    };
    let bw_for = |band: usize| -> f32 {
        for (i, window) in tables.noise.windows(2).enumerate() {
            if band >= window[0] as usize && band < window[1] as usize {
                return chirp.get(i).copied().unwrap_or(0.0);
            }
        }
        0.0
    };
    let mut out = Vec::with_capacity(current.len());
    for l in 0..current.len() {
        let (x0, x1, x2) = (
            slot_at(l as isize),
            slot_at(l as isize - 1),
            slot_at(l as isize - 2),
        );
        let mut slot = [SbrQmfSample::default(); 64];
        slot[..kx].copy_from_slice(&x0[..kx]);
        for patch in patches {
            let (src, dst, num) = (
                patch.source_start as usize,
                patch.target_start as usize,
                patch.num as usize,
            );
            for offset in 0..num {
                let (p, k) = (src + offset, dst + offset);
                if p >= 32 || k >= 64 {
                    continue;
                }
                let bw = bw_for(k);
                let (a0, a1) = alpha[p];
                // x[p] + bw*a0*x1[p] + bw^2*a1*x2[p]
                let t0 = (
                    bw * (a0.re * x1[p].re - a0.im * x1[p].im),
                    bw * (a0.re * x1[p].im + a0.im * x1[p].re),
                );
                let bw2 = bw * bw;
                let t1 = (
                    bw2 * (a1.re * x2[p].re - a1.im * x2[p].im),
                    bw2 * (a1.re * x2[p].im + a1.im * x2[p].re),
                );
                slot[k] = SbrQmfSample {
                    re: x0[p].re + t0.0 + t1.0,
                    im: x0[p].im + t0.1 + t1.1,
                };
            }
        }
        out.push(slot);
    }
    out
}

/// Gain/noise smoothing FIR weights (§4.6.18.7.6) for
/// the current and previous four slots; they sum to 1.
const SBR_SMOOTHING_WEIGHTS: [f32; 5] = [
    0.33333333333333,
    0.30150283239582,
    0.21816949906249,
    0.11516383427084,
    0.03183050093751,
];

fn smooth_value(current: f32, history: &[f32; 4]) -> f32 {
    let w = &SBR_SMOOTHING_WEIGHTS;
    w[0] * current + w[1] * history[0] + w[2] * history[1] + w[3] * history[2] + w[4] * history[3]
}

/// One frame of HF generation output: 2048 output-rate
/// PCM samples (2x the 1024-sample core frame) and the
/// 32 assembled 64-band QMF slots they were synthesized
/// from, for inspection and numeric proof.
#[derive(Clone, Debug, PartialEq)]
pub struct SbrHfFrame {
    pub pcm: Vec<f32>,
    pub slots: Vec<[SbrQmfSample; 64]>,
}

/// Stateful per-channel SBR HF generator (stage 4):
/// QMF analysis of the core PCM, patch transposition
/// with inverse filtering, envelope gain application
/// with smoothing across envelopes, added noise and
/// sinusoids, and QMF synthesis to output-rate PCM.
///
/// Scope limits, stated plainly: one channel per
/// generator (coupled pairs are unmapped internally,
/// but each channel needs its own generator); the
/// envelope grid must cover the nominal frame exactly
/// (borders `[0, 32]` QMF slots) — variable borders
/// crossing into neighbouring frames need envelope
/// carry-over that is not implemented and are rejected
/// with an error; the added-noise sequence is a
/// deterministic local generator with the reference
/// distribution (uniform components), not the normative
/// table. Parametric Stereo rides the extension
/// container and is decoded by [`crate::aac_ps`]; the
/// assembled QMF slots are its input.
#[derive(Clone, Debug)]
pub struct SbrHfGenerator {
    analysis: SbrQmfAnalysis,
    synthesis: SbrQmfSynthesis,
    /// Last low-band slots of previous frames, oldest
    /// first (up to 8, completing the 40-slot alpha
    /// history with the current frame's 32).
    prev_low: Vec<[SbrQmfSample; 32]>,
    chirp: Vec<f32>,
    prev_invf_modes: Vec<u8>,
    gain_history: Vec<[f32; 4]>,
    noise_history: Vec<[f32; 4]>,
    history_seeded: bool,
    /// Band-table signature the chirp/gain state belongs
    /// to; a change resets that state.
    table_signature: Option<(u8, u8, Vec<u8>, Vec<u8>, Vec<u8>)>,
    noise_state: u32,
    sine_index: usize,
    prev_transient_last: bool,
}

impl Default for SbrHfGenerator {
    fn default() -> Self {
        Self::new()
    }
}

impl SbrHfGenerator {
    pub fn new() -> Self {
        Self {
            analysis: SbrQmfAnalysis::new(),
            synthesis: SbrQmfSynthesis::new(),
            prev_low: Vec::new(),
            chirp: Vec::new(),
            prev_invf_modes: Vec::new(),
            gain_history: Vec::new(),
            noise_history: Vec::new(),
            history_seeded: false,
            table_signature: None,
            noise_state: 0x2545_F491,
            sine_index: 0,
            prev_transient_last: false,
        }
    }

    /// Clear all filterbank and adaptation state.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Deterministic added-noise sample: independent
    /// uniform(-1, 1) components, matching the
    /// reference noise distribution (mean energy 2/3).
    fn next_noise(&mut self) -> SbrQmfSample {
        let mut component = || {
            self.noise_state = self
                .noise_state
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            ((self.noise_state >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0
        };
        SbrQmfSample {
            re: component(),
            im: component(),
        }
    }

    /// Generate one SBR frame: 1024 core-rate PCM
    /// samples plus the decoded SBR payload for
    /// `channel` in, 2048 output-rate PCM samples out.
    /// Coupled pairs (`bs_coupling`) are unmapped from
    /// the level/balance channels internally.
    pub fn process_frame(
        &mut self,
        core_pcm: &[f32; 1024],
        decoded: &SbrDecoded,
        channel: usize,
    ) -> DecodeResult<SbrHfFrame> {
        // ---- Validate everything before mutating state.
        if core_pcm.iter().any(|s| !s.is_finite()) {
            return Err(DecodeError::Invalid(
                "AAC SBR core PCM is not finite".into(),
            ));
        }
        let tables = &decoded.tables;
        let grid = decoded
            .extension
            .channels
            .get(channel)
            .ok_or_else(|| DecodeError::Invalid("AAC SBR channel out of range".into()))?;
        let data = decoded
            .channels
            .get(channel)
            .ok_or_else(|| DecodeError::Invalid("AAC SBR channel out of range".into()))?;
        let time_grid = derive_sbr_time_grid(grid)?;
        if time_grid.env_borders.first() != Some(&0)
            || time_grid.env_borders.last() != Some(&32)
            || time_grid
                .env_borders
                .windows(2)
                .any(|w| w[1] <= w[0] || w[1] > 32)
        {
            return Err(DecodeError::Invalid(
                "AAC SBR envelope borders crossing the frame boundary are not supported yet".into(),
            ));
        }
        if data.envelopes.len() != grid.num_env
            || data.noise.len() != grid.num_noise
            || data.invf_modes.len() != tables.num_noise_bands()
            || data
                .add_harmonic
                .as_ref()
                .is_some_and(|flags| flags.len() != tables.num_env_bands(true))
        {
            return Err(DecodeError::Invalid(
                "AAC SBR channel data length mismatch".into(),
            ));
        }
        let patches = derive_sbr_patches(tables)?;
        let limiter = derive_sbr_limiter_bands(tables, &patches, decoded.header.limiter_bands)?;

        // Dequantize envelope energies / noise ratios,
        // unmapping a coupled pair when needed.
        let coupling = decoded.extension.coupling.unwrap_or(false);
        let amp_res = effective_amp_res(&decoded.header, grid);
        let (e_orig, q_values): (Vec<Vec<f32>>, Vec<Vec<f32>>) = if coupling {
            if decoded.channels.len() != 2 {
                return Err(DecodeError::Invalid(
                    "AAC SBR coupled pair without two channels".into(),
                ));
            }
            let (level, balance) = (&decoded.channels[0], &decoded.channels[1]);
            if level.envelopes.len() != balance.envelopes.len()
                || level.noise.len() != balance.noise.len()
            {
                return Err(DecodeError::Invalid(
                    "AAC SBR coupled channel length mismatch".into(),
                ));
            }
            // Decoded balance values are pan-centred
            // (start-value offset already subtracted, so 0
            // is centre); the dequantizers take the pan
            // value itself as centre, so add it back.
            let pan: i16 = if amp_res { 12 } else { 24 };
            let mut envs = Vec::with_capacity(level.envelopes.len());
            for (l, b) in level.envelopes.iter().zip(&balance.envelopes) {
                let b: Vec<i16> = b.iter().map(|v| v + pan).collect();
                let (left, right) = dequantize_sbr_coupled_envelope(l, &b, amp_res)?;
                envs.push(if channel == 0 { left } else { right });
            }
            let mut noises = Vec::with_capacity(level.noise.len());
            for (l, b) in level.noise.iter().zip(&balance.noise) {
                let b: Vec<i16> = b.iter().map(|v| v + 12).collect();
                let (left, right) = dequantize_sbr_coupled_noise(l, &b)?;
                noises.push(if channel == 0 { left } else { right });
            }
            (envs, noises)
        } else {
            (
                data.envelopes
                    .iter()
                    .map(|env| dequantize_sbr_envelope(env, amp_res))
                    .collect(),
                data.noise
                    .iter()
                    .map(|noise| dequantize_sbr_noise(noise))
                    .collect(),
            )
        };
        for (env, values) in e_orig.iter().enumerate() {
            if values.len() != tables.num_env_bands(grid.freq_res[env])
                || values.iter().any(|v| !v.is_finite() || *v < 0.0)
            {
                return Err(DecodeError::Invalid(
                    "AAC SBR envelope energy mismatch".into(),
                ));
            }
        }
        if q_values.iter().any(|noise| {
            noise.len() != tables.num_noise_bands()
                || noise.iter().any(|v| !v.is_finite() || *v < 0.0)
        }) {
            return Err(DecodeError::Invalid("AAC SBR noise floor mismatch".into()));
        }

        // Sinusoid mapping: a signalled high-resolution
        // band maps its whole QMF range as s_mapped
        // (patched gain reduced there) with the sinusoid
        // itself at the band's first QMF subband
        // (s_index).
        let (kx, k2) = (tables.kx as usize, tables.k2 as usize);
        let m = k2 - kx;
        let mut s_index = vec![false; m];
        let mut s_mapped = vec![false; m];
        if let Some(flags) = &data.add_harmonic {
            for (i, &flag) in flags.iter().enumerate() {
                if flag {
                    let (lo, hi) = (tables.high[i] as usize, tables.high[i + 1] as usize);
                    if lo >= kx && hi <= k2 && lo < hi {
                        s_index[lo - kx] = true;
                        for band in lo..hi {
                            s_mapped[band - kx] = true;
                        }
                    }
                }
            }
        }

        // ---- Reset adaptation state on table change.
        let signature = (
            tables.kx,
            tables.k2,
            tables.noise.clone(),
            tables.high.clone(),
            tables.low.clone(),
        );
        if self.table_signature.as_ref() != Some(&signature) {
            self.chirp = vec![0.0; tables.num_noise_bands()];
            self.prev_invf_modes = vec![0; tables.num_noise_bands()];
            self.gain_history = vec![[0.0; 4]; m];
            self.noise_history = vec![[0.0; 4]; m];
            self.history_seeded = false;
            self.table_signature = Some(signature);
        }

        // ---- Analysis, alpha coefficients, chirp update.
        let mut low_slots = Vec::with_capacity(32);
        for slot in 0..32 {
            let mut input = [0.0f32; 32];
            input.copy_from_slice(&core_pcm[slot * 32..slot * 32 + 32]);
            low_slots.push(self.analysis.process(&input));
        }
        let mut history: Vec<[SbrQmfSample; 32]> =
            vec![[SbrQmfSample::default(); 32]; 8 - self.prev_low.len().min(8)];
        history.extend_from_slice(&self.prev_low);
        history.extend_from_slice(&low_slots);
        let mut alpha = [(SbrQmfSample::default(), SbrQmfSample::default()); 32];
        for (band, coefficients) in alpha.iter_mut().enumerate() {
            *coefficients = sbr_alpha_coefficients(&history, band);
        }
        for (i, &mode) in data.invf_modes.iter().enumerate() {
            let prev_mode = self.prev_invf_modes.get(i).copied().unwrap_or(0);
            let prev_bw = self.chirp.get(i).copied().unwrap_or(0.0);
            if i < self.chirp.len() {
                self.chirp[i] = sbr_chirp_factor(prev_mode, mode, prev_bw);
            }
        }
        self.prev_invf_modes = data.invf_modes.clone();

        let patched = generate_patched_slots(
            tables,
            &patches,
            &self.chirp,
            &alpha,
            &low_slots,
            &self.prev_low,
        );

        // ---- Envelope adjustment and assembly.
        // bs_smoothing_mode = 0 enables the smoothing FIR;
        // 1 (the header default) disables it.
        let smoothing_enabled = !decoded.header.smoothing_mode;
        let mut slots: Vec<[SbrQmfSample; 64]> = Vec::with_capacity(32);
        for env in 0..grid.num_env {
            let (start, end) = (time_grid.env_borders[env], time_grid.env_borders[env + 1]);
            let noise_index = time_grid
                .noise_borders
                .windows(2)
                .position(|w| start >= w[0] && start < w[1])
                .unwrap_or(q_values.len() - 1);
            let transient = time_grid.transient_env == Some(env);
            // The gain denominator also drops the noise
            // term for the envelope after a transient.
            let gain_transient = transient || (env == 0 && self.prev_transient_last);
            let energies: Vec<[f32; 64]> = patched[start..end]
                .iter()
                .map(|slot| {
                    let mut energy = [0.0f32; 64];
                    for (band, sample) in slot.iter().enumerate() {
                        energy[band] = sample.energy();
                    }
                    energy
                })
                .collect();
            let gains = compute_sbr_envelope_gains(
                tables,
                &limiter,
                decoded.header.limiter_gains,
                decoded.header.interpol_freq,
                grid.freq_res[env],
                &e_orig[env],
                &q_values[noise_index],
                &energies,
                gain_transient,
                &s_index,
                &s_mapped,
            )?;
            if !self.history_seeded {
                for band in 0..m {
                    self.gain_history[band] = [gains.gain[band]; 4];
                    self.noise_history[band] = [gains.noise_level[band]; 4];
                }
                self.history_seeded = true;
            }
            for slot_index in start..end {
                let mut slot = patched[slot_index];
                // Sinusoid phase signs cycle per slot; the
                // imaginary sign flips per band.
                let phi =
                    [(1.0f32, 1.0f32), (1.0, -1.0), (-1.0, -1.0), (-1.0, 1.0)][self.sine_index % 4];
                for band in 0..m {
                    let (mut gain, mut noise_level) = (gains.gain[band], gains.noise_level[band]);
                    if smoothing_enabled && !transient {
                        gain = smooth_value(gain, &self.gain_history[band]);
                        noise_level = smooth_value(noise_level, &self.noise_history[band]);
                    }
                    self.gain_history[band].rotate_right(1);
                    self.gain_history[band][0] = gains.gain[band];
                    self.noise_history[band].rotate_right(1);
                    self.noise_history[band][0] = gains.noise_level[band];

                    let k = kx + band;
                    let mut sample = SbrQmfSample {
                        re: slot[k].re * gain,
                        im: slot[k].im * gain,
                    };
                    // The noise sequence advances for every
                    // HF band, signalled sinusoid or not.
                    let noise = self.next_noise();
                    let sine_level = gains.sine_level[band];
                    if sine_level > 0.0 {
                        let im_sign = if band % 2 == 0 { phi.1 } else { -phi.1 };
                        if transient {
                            // Transient envelopes carry the
                            // sinusoid on one component only,
                            // alternating per slot.
                            if self.sine_index % 2 == 0 {
                                sample.re += sine_level * phi.0;
                            } else {
                                sample.im += sine_level * im_sign;
                            }
                        } else {
                            sample.re += sine_level * phi.0;
                            sample.im += sine_level * im_sign;
                        }
                    } else if !transient {
                        sample.re += noise_level * noise.re;
                        sample.im += noise_level * noise.im;
                    }
                    slot[k] = sample;
                }
                self.sine_index = (self.sine_index + 1) % 4;
                slots.push(slot);
            }
        }
        self.prev_transient_last = time_grid.transient_env == Some(grid.num_env - 1);
        self.prev_low = low_slots[24..].to_vec();

        let mut pcm = Vec::with_capacity(2048);
        for slot in &slots {
            pcm.extend_from_slice(&self.synthesis.process(slot));
        }
        Ok(SbrHfFrame { pcm, slots })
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
        assert_eq!(decoded.extension_ids, vec![2]);
        // The stub PS element (6 zero bits, no previous
        // PS header) is recorded, not fatal to the SBR.
        assert!(decoded.ps.is_none());
        assert!(
            decoded
                .ps_error
                .as_deref()
                .is_some_and(|e| e.contains("without header")),
            "{:?}",
            decoded.ps_error
        );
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

    #[test]
    fn qmf_prototype_structure() {
        let c = sbr_qmf_prototype();
        assert_eq!(c[0], 0.0);
        // Peak tap at index 320, mirror symmetry around it
        // up to 383, then the 640-n mirror with sign flips
        // only at 384 and 512.
        let peak = c
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
            .unwrap();
        assert_eq!(peak.0, 320);
        assert!((c[320] - 0.85373856005937).abs() < 1e-9);
        assert_eq!(c[321], c[319]);
        assert_eq!(c[383], c[257]);
        assert_eq!(c[384], -c[256]);
        assert_eq!(c[385], c[255]);
        assert_eq!(c[512], -c[128]);
        assert_eq!(c[513], c[127]);
        assert_eq!(c[639], c[1]);
        let energy: f32 = c.iter().map(|v| v * v).sum();
        // The prototype is normalised to unit energy
        // per subband: sum c^2 = 64 exactly (to f32).
        assert!((energy - 64.0).abs() < 0.01, "energy {energy}");
    }

    #[test]
    fn qmf_analysis_tone_localization() {
        // Sine at the centre of analysis band 10:
        // (10.5)/64 cycles per core sample.
        let mut analysis = SbrQmfAnalysis::new();
        let mut slot = [SbrQmfSample::default(); 32];
        for t in 0..256 {
            let mut input = [0.0f32; 32];
            for (i, sample) in input.iter_mut().enumerate() {
                let n = t * 32 + i;
                *sample = (2.0 * std::f32::consts::PI * 10.5 / 64.0 * n as f32).sin();
            }
            slot = analysis.process(&input);
        }
        let energies: Vec<f32> = slot.iter().map(|s| s.energy()).collect();
        let total: f32 = energies.iter().sum();
        let peak = energies
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap()
            .0;
        assert_eq!(peak, 10, "energies {energies:?}");
        assert!(
            energies[10] / total > 0.99,
            "band 10 share {}",
            energies[10] / total
        );
        // Far bands are strongly suppressed.
        assert!(energies[0] / total < 0.01);
        assert!(energies[31] / total < 0.01);
    }

    #[test]
    fn qmf_analysis_synthesis_round_trip() {
        // Low-band sine (analysis band 8 centre) through
        // 32-band analysis and 64-band synthesis with the
        // HF half zeroed: the output is the 2x-upsampled
        // sine (8.5/128 cycles per output sample) after
        // the filterbank delay, with near-unity gain.
        let mut analysis = SbrQmfAnalysis::new();
        let mut synthesis = SbrQmfSynthesis::new();
        let mut output = Vec::new();
        for t in 0..512 {
            let mut input = [0.0f32; 32];
            for (i, sample) in input.iter_mut().enumerate() {
                let n = t * 32 + i;
                *sample = (2.0 * std::f32::consts::PI * 8.5 / 64.0 * n as f32).sin();
            }
            let low = analysis.process(&input);
            let mut slot = [SbrQmfSample::default(); 64];
            slot[..32].copy_from_slice(&low);
            output.extend_from_slice(&synthesis.process(&slot));
        }
        // Fit delay/gain by correlation against the ideal
        // upsampled sine over the steady-state tail.
        let tail = &output[output.len() - 8192..];
        let reference: Vec<f32> = (0..tail.len() + 4096)
            .map(|n| {
                (2.0 * std::f32::consts::PI * 8.5 / 128.0 * (output.len() - 8192 + n) as f32).sin()
            })
            .collect();
        let (mut best_delay, mut best_err) = (0usize, f32::MAX);
        for delay in 0..4096 {
            let err: f32 = tail
                .iter()
                .zip(&reference[delay..delay + tail.len()])
                .map(|(a, b)| (a - b) * (a - b))
                .sum::<f32>()
                / tail.len() as f32;
            if err < best_err {
                best_err = err;
                best_delay = delay;
            }
        }
        let rms = best_err.sqrt();
        assert!(
            rms < 0.005,
            "round-trip RMS error {rms} at delay {best_delay}"
        );
    }

    #[test]
    fn qmf_synthesis_hf_tone() {
        // A single rotating subband sample in band 40
        // (phase advancing pi*(40.5) per slot) synthesizes
        // a sine at 40.5/128 cycles per output sample.
        let mut synthesis = SbrQmfSynthesis::new();
        let mut output = Vec::new();
        for t in 0..256 {
            let mut slot = [SbrQmfSample::default(); 64];
            let phase = std::f32::consts::PI * 40.5 * t as f32;
            slot[40] = SbrQmfSample {
                re: phase.cos(),
                im: phase.sin(),
            };
            output.extend_from_slice(&synthesis.process(&slot));
        }
        let tail = &output[output.len() - 4096..];
        // Fit amplitude/delay by correlation: the output
        // must be a clean sine at the band frequency
        // (residual after best-fit sine+cosine small).
        let (mut ss, mut cc, mut sc, mut ys, mut yc, mut yy) =
            (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for (i, &y) in tail.iter().enumerate() {
            let phase =
                2.0 * std::f64::consts::PI * 40.5 / 128.0 * (output.len() - 4096 + i) as f64;
            let (s, c) = (phase.sin(), phase.cos());
            ss += s * s;
            cc += c * c;
            sc += s * c;
            ys += y as f64 * s;
            yc += y as f64 * c;
            yy += y as f64 * y as f64;
        }
        let det = ss * cc - sc * sc;
        let a = (ys * cc - yc * sc) / det;
        let b = (yc * ss - ys * sc) / det;
        let residual = (yy - a * ys - b * yc) / tail.len() as f64;
        let amplitude = (a * a + b * b).sqrt();
        assert!(amplitude > 0.01, "HF tone amplitude {amplitude}");
        assert!(
            residual.sqrt() < 0.01 * amplitude,
            "HF tone residual {} vs amplitude {amplitude}",
            residual.sqrt()
        );
    }

    #[test]
    fn patches_and_limiter_tables() {
        // 44.1 kHz, defaults: k0 = 13, k2 = 43 (stage-2
        // hand-derived example), xover 0 so kx = 13.
        let header = header_struct(4, 8, 0, 2, true, 2);
        let tables = derive_sbr_band_tables(&header, 44_100).unwrap();
        assert_eq!((tables.k0, tables.kx, tables.k2), (13, 13, 43));
        let patches = derive_sbr_patches(&tables).unwrap();
        // Patches tile [kx, k2) contiguously (a dropped
        // trailing patch narrower than 3 may leave a gap
        // at the very top), sources inside the low band.
        let mut target = tables.kx;
        for patch in &patches {
            assert_eq!(patch.target_start, target);
            assert!(patch.num >= 1);
            assert!(patch.source_start + patch.num <= 32);
            target += patch.num;
        }
        assert!(target <= tables.k2 && tables.k2 - target < 3);
        // Applying the map copies the named source bands.
        let mut low = [SbrQmfSample::default(); 32];
        for (k, sample) in low.iter_mut().enumerate() {
            sample.re = k as f32;
        }
        let slot = apply_sbr_patches(&tables, &patches, &low).unwrap();
        for k in 0..tables.kx as usize {
            assert_eq!(slot[k].re, k as f32);
        }
        for patch in &patches {
            for x in 0..patch.num as usize {
                assert_eq!(
                    slot[patch.target_start as usize + x].re,
                    (patch.source_start as usize + x) as f32
                );
            }
        }
        // Limiter tables: 0 = single band; 1..=3 span
        // [kx, k2] with strictly increasing borders.
        assert_eq!(
            derive_sbr_limiter_bands(&tables, &patches, 0).unwrap(),
            vec![tables.kx, tables.k2]
        );
        for bands in 1..=3 {
            let lim = derive_sbr_limiter_bands(&tables, &patches, bands).unwrap();
            assert_eq!(*lim.first().unwrap(), tables.kx);
            assert_eq!(*lim.last().unwrap(), tables.k2);
            assert!(lim.windows(2).all(|w| w[1] > w[0]), "{lim:?}");
        }
        assert!(derive_sbr_limiter_bands(&tables, &patches, 4).is_err());
    }

    #[test]
    fn dequantization_and_coupled_unmapping() {
        // 1.5 dB: E = 64 * 2^(q/2); 3 dB: 64 * 2^q.
        assert_eq!(
            dequantize_sbr_envelope(&[0, 2, -2], false),
            vec![64.0, 128.0, 32.0]
        );
        assert_eq!(
            dequantize_sbr_envelope(&[0, 1, -1], true),
            vec![64.0, 128.0, 32.0]
        );
        // Noise: Q = 2^(6-q).
        assert_eq!(dequantize_sbr_noise(&[6, 0, 12]), vec![1.0, 64.0, 0.015625]);
        // Coupled, centred balance (24 at 1.5 dB): equal
        // split, sum = 2E... per spec E0 = E1 = E here
        // because 2E/(1+1) = E.
        let (l, r) = dequantize_sbr_coupled_envelope(&[2], &[24], false).unwrap();
        assert_eq!((l[0], r[0]), (128.0, 128.0));
        // Balance 26 (b = 2^-1): E0 = 2E/1.5, E1 = 2E/3.
        let (l, r) = dequantize_sbr_coupled_envelope(&[2], &[26], false).unwrap();
        assert!((l[0] - 256.0 / 1.5).abs() < 1e-3);
        assert!((r[0] - 256.0 / 3.0).abs() < 1e-3);
        assert!(dequantize_sbr_coupled_envelope(&[1, 2], &[24], false).is_err());
        let (l, r) = dequantize_sbr_coupled_noise(&[6], &[12]).unwrap();
        assert_eq!((l[0], r[0]), (1.0, 1.0));
        assert!(dequantize_sbr_coupled_noise(&[6], &[12, 12]).is_err());
    }

    #[test]
    fn envelope_gains_match_target_energy() {
        let header = header_struct(4, 8, 0, 2, true, 2);
        let tables = derive_sbr_band_tables(&header, 44_100).unwrap();
        let patches = derive_sbr_patches(&tables).unwrap();
        let limiter = derive_sbr_limiter_bands(&tables, &patches, 2).unwrap();
        let m = (tables.k2 - tables.kx) as usize;
        // Uniform target energy 64 per band, no noise
        // (Q = 0 via a large noise scalefactor is not
        // representable; use q = 2^-20 directly), current
        // HF energy 16 per band: gain should be ~2
        // (sqrt(64/16)) before limiter/boost, and the
        // boost restores the limiter-band total, so the
        // adjusted energy gain^2 * 16 ~= 64.
        let e_bands = vec![64.0f32; tables.num_env_bands(true)];
        let q_bands = vec![1e-6f32; tables.num_noise_bands()];
        let mut slot_energy = [0.0f32; 64];
        for band in tables.kx as usize..tables.k2 as usize {
            slot_energy[band] = 16.0;
        }
        let gains = compute_sbr_envelope_gains(
            &tables,
            &limiter,
            3, // limiter_gains: no cap
            true,
            true,
            &e_bands,
            &q_bands,
            &[slot_energy; 4],
            false,
            &[],
            &[],
        )
        .unwrap();
        assert_eq!(gains.gain.len(), m);
        for &g in &gains.gain {
            assert!((g - 2.0).abs() < 0.05, "gain {g}");
        }
        // With the -3 dB limiter (index 0) and a target
        // far above current energy, gains are capped near
        // sqrt(sum_orig/sum_curr) * 0.708 then boosted by
        // at most 1.585.
        let e_bands = vec![6400.0f32; tables.num_env_bands(true)];
        let gains = compute_sbr_envelope_gains(
            &tables,
            &limiter,
            0,
            true,
            true,
            &e_bands,
            &q_bands,
            &[slot_energy; 4],
            false,
            &[],
            &[],
        )
        .unwrap();
        let cap = (6400.0f32 / 16.0).sqrt() * 0.70794578 * 1.584893192;
        for &g in &gains.gain {
            assert!(g <= cap + 1e-3, "gain {g} over cap {cap}");
            assert!(g > 1.0);
        }
        // Input mismatches are honest errors.
        assert!(compute_sbr_envelope_gains(
            &tables,
            &limiter,
            3,
            true,
            true,
            &[64.0],
            &q_bands,
            &[slot_energy],
            false,
            &[],
            &[],
        )
        .is_err());
        assert!(compute_sbr_envelope_gains(
            &tables,
            &limiter,
            4,
            true,
            true,
            &e_bands,
            &q_bands,
            &[slot_energy],
            false,
            &[],
            &[],
        )
        .is_err());
    }

    /// Manually assembled decoded payload (44.1 kHz
    /// tables as in `band_tables_44100_hand_derived`:
    /// kx 13, k2 43, 16 high bands, NQ 3), FIXFIX with a
    /// single high-resolution envelope, flat envelope /
    /// noise values. Envelope energy is
    /// `64 * 2^(env_q/2)`, noise ratio `2^(6-noise_q)`.
    fn decoded_fixture(
        env_q: i16,
        noise_q: i16,
        invf: u8,
        add_harmonic: Option<Vec<bool>>,
    ) -> SbrDecoded {
        let header = header_struct(4, 8, 0, 2, true, 2);
        let tables = derive_sbr_band_tables(&header, 44_100).unwrap();
        let grid = SbrChannelGrid {
            frame_class: SbrFrameClass::FixFix,
            num_env: 1,
            num_noise: 1,
            var_bord_0: None,
            var_bord_1: None,
            rel_bord_0: Vec::new(),
            rel_bord_1: Vec::new(),
            pointer: None,
            freq_res: vec![true],
            df_env: vec![false],
            df_noise: vec![false],
        };
        SbrDecoded {
            extension: SbrExtension {
                crc_present: false,
                crc_bits: None,
                header: Some(header),
                coupling: None,
                channels: vec![grid],
                bits_consumed: 0,
                unparsed_bits: 0,
            },
            header,
            tables,
            channels: vec![SbrChannelData {
                invf_modes: vec![invf; 3],
                envelopes: vec![vec![env_q; 16]],
                noise: vec![vec![noise_q; 3]],
                add_harmonic,
            }],
            extension_id: None,
            extension_ids: Vec::new(),
            ps: None,
            ps_error: None,
            extension_bits: 0,
            bits_consumed: 0,
            unparsed_bits: 0,
        }
    }

    fn core_noise(state: &mut u32, amp: f32) -> [f32; 1024] {
        let mut out = [0.0f32; 1024];
        for sample in out.iter_mut() {
            *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *sample = (((*state >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0) * amp;
        }
        out
    }

    /// Mean HF energy per QMF band over the frame's
    /// slots, indexed by `band - kx`.
    fn hf_band_energies(frame: &SbrHfFrame, tables: &SbrBandTables) -> Vec<f32> {
        let (kx, k2) = (tables.kx as usize, tables.k2 as usize);
        (kx..k2)
            .map(|band| {
                frame
                    .slots
                    .iter()
                    .map(|slot| slot[band].energy())
                    .sum::<f32>()
                    / frame.slots.len() as f32
            })
            .collect()
    }

    #[test]
    fn time_grid_borders_and_transient() {
        let grid = |class, num_env, var0, var1, rel0, rel1, pointer| SbrChannelGrid {
            frame_class: class,
            num_env,
            num_noise: if num_env > 1 { 2 } else { 1 },
            var_bord_0: var0,
            var_bord_1: var1,
            rel_bord_0: rel0,
            rel_bord_1: rel1,
            pointer,
            freq_res: vec![true; num_env],
            df_env: vec![false; num_env],
            df_noise: vec![false; if num_env > 1 { 2 } else { 1 }],
        };
        // FIXFIX 2 envelopes: even split of 32 QMF slots.
        let t = derive_sbr_time_grid(&grid(
            SbrFrameClass::FixFix,
            2,
            None,
            None,
            vec![],
            vec![],
            None,
        ))
        .unwrap();
        assert_eq!(t.env_borders, vec![0, 16, 32]);
        assert_eq!(t.noise_borders, vec![0, 16, 32]);
        assert_eq!(t.transient_env, None);
        // VARFIX: lead 1, rel 2 -> borders 1, 3, 16 time
        // slots; pointer 1 -> transient envelope 0.
        let t = derive_sbr_time_grid(&grid(
            SbrFrameClass::VarFix,
            2,
            Some(1),
            None,
            vec![2],
            vec![],
            Some(1),
        ))
        .unwrap();
        assert_eq!(t.env_borders, vec![2, 6, 32]);
        assert_eq!(t.transient_env, Some(0));
        // FIXVAR: trail 16+2=18, rel_trail 3,2 ->
        // borders 0, 18-5, 18-3, 18; pointer 2 ->
        // transient envelope 3+1-2 = 2.
        let t = derive_sbr_time_grid(&grid(
            SbrFrameClass::FixVar,
            3,
            None,
            Some(2),
            vec![],
            vec![3, 2],
            Some(2),
        ))
        .unwrap();
        assert_eq!(t.env_borders, vec![0, 26, 30, 36]);
        assert_eq!(t.noise_borders, vec![0, 30, 36]);
        assert_eq!(t.transient_env, Some(2));
        // VARVAR pointer 0: no transient, noise split at
        // the middle envelope border.
        let t = derive_sbr_time_grid(&grid(
            SbrFrameClass::VarVar,
            3,
            Some(1),
            Some(1),
            vec![2],
            vec![3],
            Some(0),
        ))
        .unwrap();
        assert_eq!(t.env_borders, vec![2, 6, 28, 34]);
        assert_eq!(t.noise_borders, vec![2, 6, 34]);
        assert_eq!(t.transient_env, None);
        // FIXFIX with 3 envelopes cannot divide the frame.
        assert!(derive_sbr_time_grid(&grid(
            SbrFrameClass::FixFix,
            3,
            None,
            None,
            vec![],
            vec![],
            None,
        ))
        .is_err());
    }

    #[test]
    fn chirp_factor_transitions() {
        // Steady modes converge to the table values.
        let mut bw = 0.0;
        for _ in 0..50 {
            bw = sbr_chirp_factor(3, 3, bw);
        }
        assert!((bw - 0.98).abs() < 1e-4, "bw {bw}");
        // Off -> low uses the 0.6 transition target.
        let bw = sbr_chirp_factor(0, 1, 0.0);
        assert!((bw - 0.90625 * 0.6).abs() < 1e-6, "bw {bw}");
        // Decreasing chirp adapts faster (0.75 weight).
        let bw = sbr_chirp_factor(3, 0, 0.98);
        assert!((bw - 0.25 * 0.98).abs() < 1e-6, "bw {bw}");
        // Small values snap to zero.
        assert_eq!(sbr_chirp_factor(2, 0, 0.01), 0.0);
        assert_eq!(sbr_chirp_factor(0, 0, 0.0), 0.0);
    }

    #[test]
    fn alpha_whitening_attenuates_tone() {
        // Pure tone rotating by pi/2 per slot in every
        // low band: alpha0 = -exp(j*pi/2) = (0, -1),
        // alpha1 = 0.
        let tone = |l: isize| {
            let phase = std::f32::consts::FRAC_PI_2 * l as f32;
            [SbrQmfSample {
                re: phase.cos(),
                im: phase.sin(),
            }; 32]
        };
        let history: Vec<[SbrQmfSample; 32]> = (0..40).map(tone).collect();
        let (a0, a1) = sbr_alpha_coefficients(&history, 5);
        assert!(
            a0.re.abs() < 0.05 && (a0.im + 1.0).abs() < 0.05,
            "a0 {a0:?}"
        );
        assert!(a1.energy().sqrt() < 0.05, "a1 {a1:?}");
        // Silence gives zero coefficients, not NaN.
        let silent = vec![[SbrQmfSample::default(); 32]; 40];
        let (a0, a1) = sbr_alpha_coefficients(&silent, 5);
        assert_eq!((a0.energy(), a1.energy()), (0.0, 0.0));

        // Patched HF of the tone: unit magnitude with
        // inverse filtering off, attenuated to ~1-bw
        // with strong whitening.
        let header = header_struct(4, 8, 0, 2, true, 2);
        let tables = derive_sbr_band_tables(&header, 44_100).unwrap();
        let patches = derive_sbr_patches(&tables).unwrap();
        let alpha = [(SbrQmfSample { re: 0.0, im: -1.0 }, SbrQmfSample::default()); 32];
        let current: Vec<_> = (0..4).map(tone).collect();
        let prev: Vec<_> = (-2..0).map(tone).collect();
        let mean_hf_mag = |chirp: &[f32]| {
            let slots = generate_patched_slots(&tables, &patches, chirp, &alpha, &current, &prev);
            let (kx, k2) = (tables.kx as usize, tables.k2 as usize);
            slots
                .iter()
                .flat_map(|slot| slot[kx..k2].iter())
                .map(|s| s.energy().sqrt())
                .sum::<f32>()
                / (slots.len() * (k2 - kx)) as f32
        };
        let off = mean_hf_mag(&[0.0; 3]);
        let strong = mean_hf_mag(&[0.98; 3]);
        eprintln!("patched tone magnitude: off {off:.4}, strong {strong:.4}");
        assert!((off - 1.0).abs() < 0.05, "off {off}");
        assert!(strong < 0.1 && strong > 0.005, "strong {strong}");
    }

    #[test]
    fn gain_smoothing_fir_step() {
        // Weights sum to 1; a step 1 -> 2 first moves by
        // the current-slot weight, then converges in
        // five slots.
        let sum: f32 = SBR_SMOOTHING_WEIGHTS.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "weight sum {sum}");
        let mut history = [1.0f32; 4];
        let mut values = Vec::new();
        for _ in 0..6 {
            values.push(smooth_value(2.0, &history));
            history.rotate_right(1);
            history[0] = 2.0;
        }
        assert!((values[0] - (1.0 + SBR_SMOOTHING_WEIGHTS[0])).abs() < 1e-6);
        assert!(values[..5].windows(2).all(|w| w[1] > w[0]), "{values:?}");
        assert!((values[4] - 2.0).abs() < 1e-6, "{values:?}");
    }

    #[test]
    fn hf_generation_matches_envelope_target() {
        // Synthetic spec-syntax payload (no HE-AAC
        // encoder; see module docs): 44.1 kHz, FIXFIX 2
        // envelopes, flat envelope q=0 (target energy 64
        // per band), noise q=12 (ratio 2^-6), inverse
        // filtering intermediate, smoothing enabled
        // (bs_smoothing_mode = 0).
        let mut w = Writer::default();
        w.flag(true); // header_flag
        w.flag(false); // amp_res 1.5 dB
        w.put(4, 4); // start_freq
        w.put(8, 4); // stop_freq
        w.put(0, 3); // xover_band
        w.put(0, 2); // reserved
        w.flag(false); // extra_1
        w.flag(true); // extra_2
        w.put(2, 2); // limiter_bands
        w.put(2, 2); // limiter_gains
        w.flag(true); // interpol_freq
        w.flag(false); // smoothing_mode: smoothing on
        w.flag(false); // data_extra
        w.put(0, 2); // FIXFIX
        w.put(1, 2); // num_env = 2
        w.flag(true); // freq_res high
        w.flag(false); // df_env[0]
        w.flag(false); // df_env[1]
        w.flag(false); // df_noise[0]
        w.flag(false); // df_noise[1]
        for _ in 0..3 {
            w.put(2, 2); // invf intermediate
        }
        for _ in 0..2 {
            w.put(0, 7); // envelope start q=0
            for _ in 0..15 {
                w.huff(&F_ENV_1_5, 0);
            }
        }
        for _ in 0..2 {
            w.put(12, 5); // noise start q=12
            w.huff(&F_ENV_3, 0);
            w.huff(&F_ENV_3, 0);
        }
        w.flag(false); // no harmonics
        w.flag(false); // no extended data
        let decoded =
            decode_sbr_extension_data(&w.bytes(), 0, w.bits.len(), 0, false, None, 44_100, &[])
                .unwrap();
        assert_eq!(decoded.bits_consumed, w.bits.len());

        // Broadband core noise, 24 frames to settle the
        // filterbanks, chirp factors and gain smoothing.
        let mut generator = SbrHfGenerator::new();
        let mut state = 0x1234_5678u32;
        let mut frame = None;
        for _ in 0..24 {
            let core = core_noise(&mut state, 0.3);
            frame = Some(generator.process_frame(&core, &decoded, 0).unwrap());
        }
        let frame = frame.unwrap();
        assert_eq!(frame.pcm.len(), 2048);
        assert_eq!(frame.slots.len(), 32);
        assert!(frame.pcm.iter().all(|s| s.is_finite()));
        let rms = (frame.pcm.iter().map(|s| s * s).sum::<f32>() / frame.pcm.len() as f32).sqrt();
        // Mean HF energy over patch-covered bands vs the
        // envelope target of 64.
        let patches = derive_sbr_patches(&decoded.tables).unwrap();
        let covered_end = patches
            .iter()
            .map(|p| p.target_start as usize + p.num as usize)
            .max()
            .unwrap();
        let energies = hf_band_energies(&frame, &decoded.tables);
        let covered = covered_end - decoded.tables.kx as usize;
        let mean_hf: f32 = energies[..covered].iter().sum::<f32>() / covered as f32;
        eprintln!(
            "HF mean energy {mean_hf:.2} vs target 64 (ratio {:.3}), PCM RMS {rms:.4}",
            mean_hf / 64.0
        );
        assert!(
            (0.75..=1.3).contains(&(mean_hf / 64.0)),
            "HF/target ratio {}",
            mean_hf / 64.0
        );
        assert!(rms > 0.01, "PCM RMS {rms}");
    }

    #[test]
    fn silence_in_silence_out() {
        // Zero envelope energy and negligible noise:
        // silent core gives silent PCM and HF slots.
        let decoded = decoded_fixture(-80, 30, 3, None);
        let mut generator = SbrHfGenerator::new();
        for _ in 0..4 {
            let frame = generator.process_frame(&[0.0; 1024], &decoded, 0).unwrap();
            let peak = frame.pcm.iter().fold(0.0f32, |a, s| a.max(s.abs()));
            assert!(peak < 1e-6, "silence peak {peak}");
            let energies = hf_band_energies(&frame, &decoded.tables);
            assert!(energies.iter().all(|e| *e < 1e-9), "{energies:?}");
        }
        // With a live core but zero envelope target, the
        // HF range stays silent (low bands pass through).
        let mut state = 0x0BAD_F00Du32;
        let frame = generator
            .process_frame(&core_noise(&mut state, 0.5), &decoded, 0)
            .unwrap();
        let energies = hf_band_energies(&frame, &decoded.tables);
        assert!(energies.iter().all(|e| *e < 1e-9), "{energies:?}");
        assert!(frame.pcm.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn noise_and_sinusoid_addition() {
        // Noise-dominated: Q = 64, target E = 64. The
        // added noise (mean energy 2/3 of its level^2)
        // carries most of the HF energy.
        let decoded = decoded_fixture(0, 0, 0, None);
        let mut generator = SbrHfGenerator::new();
        let mut state = 0x2468_ACE0u32;
        let mut frame = None;
        for _ in 0..12 {
            frame = Some(
                generator
                    .process_frame(&core_noise(&mut state, 0.3), &decoded, 0)
                    .unwrap(),
            );
        }
        let frame = frame.unwrap();
        let energies = hf_band_energies(&frame, &decoded.tables);
        let mean: f32 = energies.iter().sum::<f32>() / energies.len() as f32;
        eprintln!("noise-dominated HF mean {mean:.2} vs target 64");
        assert!(
            (0.35..=0.95).contains(&(mean / 64.0)),
            "ratio {}",
            mean / 64.0
        );

        // Sinusoid in high band 4 (QMF band high[4]=17):
        // that band's energy stands well above its
        // neighbours, which sit at the envelope target.
        let mut flags = vec![false; 16];
        flags[4] = true;
        let decoded = decoded_fixture(0, 12, 0, Some(flags));
        let mut generator = SbrHfGenerator::new();
        let mut frame = None;
        for _ in 0..12 {
            frame = Some(
                generator
                    .process_frame(&core_noise(&mut state, 0.3), &decoded, 0)
                    .unwrap(),
            );
        }
        let frame = frame.unwrap();
        let energies = hf_band_energies(&frame, &decoded.tables);
        let sine_band = decoded.tables.high[4] as usize - decoded.tables.kx as usize;
        let mut others: Vec<f32> = energies
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != sine_band)
            .map(|(_, e)| *e)
            .collect();
        others.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let median = others[others.len() / 2];
        eprintln!(
            "sine band energy {:.2} vs neighbour median {median:.2}",
            energies[sine_band]
        );
        assert!(
            energies[sine_band] > 1.3 * median,
            "sine {} vs median {median}",
            energies[sine_band]
        );
    }

    #[test]
    fn limiter_and_many_frames_stability() {
        // 120 frames alternating envelope targets (E 64 /
        // 4096), cycling inverse-filtering modes, -3 dB
        // limiter, smoothing on: everything stays finite
        // and the HF energy tracks the target within a
        // wide band (noise ratio Q=1 and smoothing
        // transitions included).
        let mut generator = SbrHfGenerator::new();
        let mut state = 0x1357_9BDFu32;
        let mut peak = 0.0f32;
        for frame_index in 0..120 {
            let env_q = if frame_index % 2 == 0 { 0 } else { 12 };
            let mut decoded = decoded_fixture(env_q, 6, (frame_index % 4) as u8, None);
            decoded.header.limiter_gains = 0;
            decoded.header.smoothing_mode = false;
            let frame = generator
                .process_frame(&core_noise(&mut state, 0.5), &decoded, 0)
                .unwrap();
            assert!(frame.pcm.iter().all(|s| s.is_finite()));
            assert!(frame
                .slots
                .iter()
                .flat_map(|slot| slot.iter())
                .all(|s| s.re.is_finite() && s.im.is_finite()));
            peak = peak.max(frame.pcm.iter().fold(0.0f32, |a, s| a.max(s.abs())));
            if frame_index >= 4 {
                let target = 64.0 * (env_q as f32 / 2.0).exp2();
                let energies = hf_band_energies(&frame, &decoded.tables);
                let mean: f32 = energies.iter().sum::<f32>() / energies.len() as f32;
                assert!(
                    (0.1..=4.5).contains(&(mean / target)),
                    "frame {frame_index} HF/target {}",
                    mean / target
                );
            }
        }
        eprintln!("120-frame PCM peak {peak:.3}");
        assert!(peak < 100.0, "peak {peak}");

        // Tonal core (most patched bands near-empty) with
        // a huge target and the -3 dB limiter: the gain
        // cap keeps the output bounded, no blow-up.
        let mut decoded = decoded_fixture(20, 12, 3, None);
        decoded.header.limiter_gains = 0;
        let mut generator = SbrHfGenerator::new();
        let mut peak = 0.0f32;
        for frame_index in 0..8 {
            let mut core = [0.0f32; 1024];
            for (i, sample) in core.iter_mut().enumerate() {
                let n = frame_index * 1024 + i;
                *sample = 0.5 * (2.0 * std::f32::consts::PI * 8.5 / 64.0 * n as f32).sin();
            }
            let frame = generator.process_frame(&core, &decoded, 0).unwrap();
            assert!(frame.pcm.iter().all(|s| s.is_finite()));
            peak = peak.max(frame.pcm.iter().fold(0.0f32, |a, s| a.max(s.abs())));
        }
        eprintln!("tonal-core huge-target PCM peak {peak:.3}");
        assert!(peak < 500.0, "peak {peak}");
    }

    #[test]
    fn hf_generator_rejects_malformed() {
        let mut generator = SbrHfGenerator::new();
        let decoded = decoded_fixture(0, 12, 0, None);
        let core = [0.0f32; 1024];
        // Channel out of range, non-finite core.
        assert!(generator.process_frame(&core, &decoded, 1).is_err());
        let mut nan_core = [0.0f32; 1024];
        nan_core[10] = f32::NAN;
        assert!(generator.process_frame(&nan_core, &decoded, 0).is_err());
        // Envelope band-count mismatch.
        let mut bad = decoded_fixture(0, 12, 0, None);
        bad.channels[0].envelopes[0].pop();
        assert!(generator.process_frame(&core, &bad, 0).is_err());
        // Variable borders crossing the frame boundary
        // are rejected, not guessed.
        let mut bad = decoded_fixture(0, 12, 0, None);
        bad.extension.channels[0].frame_class = SbrFrameClass::VarFix;
        bad.extension.channels[0].var_bord_0 = Some(2);
        bad.extension.channels[0].pointer = Some(0);
        assert!(generator.process_frame(&core, &bad, 0).is_err());
        // The generator still works after the errors.
        let frame = generator.process_frame(&core, &decoded, 0).unwrap();
        assert_eq!(frame.pcm.len(), 2048);
    }
    #[test]
    fn hf_adjuster_applies_gain_noise_sine_and_smoothing() {
        let gains = SbrEnvelopeGains {
            gain: vec![2.0, 0.5],
            noise_level: vec![3.0, 0.0],
            sine_level: vec![0.0, 4.0],
        };
        let mut adj = SbrHfAdjuster::new(7);
        let mut slots = [[SbrQmfSample::default(); 64]; 8];
        for slot in &mut slots {
            slot[10] = SbrQmfSample { re: 1.0, im: 0.0 };
            slot[11] = SbrQmfSample { re: 2.0, im: 0.0 };
            slot[9] = SbrQmfSample { re: 5.0, im: 0.0 };
        }
        adj.adjust(10, &gains, true, false, &mut slots).unwrap();
        // Low band untouched; sine band: gain 0.5 on re=2
        // plus sine level 4 at rotating phase -> energy
        // averages 1 + 16 over slots (cross term cancels
        // over full phase cycle).
        assert_eq!(slots[0][9].re, 5.0);
        let sine_e: f32 = slots.iter().map(|s| s[11].energy()).sum::<f32>() / 8.0;
        assert!((sine_e - 17.0).abs() < 2.0, "sine energy {sine_e}");
        // Noise band: patched energy 4 plus noise 9.
        let noise_e: f32 = slots.iter().map(|s| s[10].energy()).sum::<f32>() / 8.0;
        assert!((noise_e - 13.0).abs() < 4.0, "noise energy {noise_e}");
        // Smoothing: next envelope gain 4 blends to 3
        // (0.5*2+0.5*4) when not transient; transient
        // applies 4 immediately.
        let g2 = SbrEnvelopeGains {
            gain: vec![4.0, 4.0],
            noise_level: vec![0.0, 0.0],
            sine_level: vec![0.0, 0.0],
        };
        let mut slots = [[SbrQmfSample::default(); 64]; 1];
        slots[0][10] = SbrQmfSample { re: 1.0, im: 0.0 };
        adj.adjust(10, &g2, true, false, &mut slots).unwrap();
        // Smoothed noise (prev 3 -> 1.5) rides along.
        assert!((slots[0][10].re - 3.0).abs() < 1.6, "{}", slots[0][10].re);
        let mut slots = [[SbrQmfSample::default(); 64]; 1];
        slots[0][10] = SbrQmfSample { re: 1.0, im: 0.0 };
        adj.adjust(10, &g2, true, true, &mut slots).unwrap();
        assert!((slots[0][10].re - 4.0).abs() < 1e-6);
        // Mismatches are honest errors.
        assert!(adj.adjust(63, &gains, true, false, &mut slots).is_err());
        assert!(adj.adjust(10, &gains, true, false, &mut []).is_err());
    }

    #[test]
    fn synthesizer_conceals_and_applies_frame_data() {
        let mut synth = SbrSynthesizer::new(3);
        let core: [f32; 1024] = std::array::from_fn(|i| 0.5 * (i as f32 * 0.11).sin());
        // Concealment: low-band upsampling, 2048 finite
        // samples with real energy.
        let out = synth.process(&core, None);
        assert!(out.iter().all(|v| v.is_finite()));
        let rms = (out.iter().map(|v| v * v).sum::<f32>() / 2048.0).sqrt();
        assert!(rms > 0.05, "concealed rms {rms}");
        // With frame data: HF envelope energy appears.
        let header = header_struct(4, 8, 0, 2, true, 2);
        let tables = derive_sbr_band_tables(&header, 44_100).unwrap();
        let grid = SbrChannelGrid {
            frame_class: SbrFrameClass::FixFix,
            num_env: 1,
            num_noise: 1,
            var_bord_0: None,
            var_bord_1: None,
            rel_bord_0: vec![],
            rel_bord_1: vec![],
            pointer: None,
            freq_res: vec![true],
            df_env: vec![false],
            df_noise: vec![false],
        };
        assert_eq!(sbr_envelope_borders(&grid), vec![0, 32]);
        let frame = SbrFrameData {
            header,
            tables: tables.clone(),
            grid,
            envelope_energies: vec![vec![64.0; tables.num_env_bands(true)]],
            noise_levels: vec![vec![0.01; tables.num_noise_bands()]],
            add_harmonic: None,
        };
        let out2 = synth.process(&core, Some(&frame));
        assert!(out2.iter().all(|v| v.is_finite()));
        let rms2 = (out2.iter().map(|v| v * v).sum::<f32>() / 2048.0).sqrt();
        assert!(rms2 > rms, "SBR rms {rms2} vs concealed {rms}");
    }
}
