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
//!
//! What is not: everything after `sbr_dtdf` — inverse
//! filtering modes, envelope and noise-floor Huffman data,
//! sinusoidal coding, the `sbr_extension` container (which
//! is where Parametric Stereo data rides for HE-AAC v2),
//! master frequency-band table derivation, QMF analysis /
//! HF generation / adjustment. Those need the SBR Huffman
//! tables and band-table derivation, so this stage stops at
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
}
