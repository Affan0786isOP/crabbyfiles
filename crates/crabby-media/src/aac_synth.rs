//! AAC synthesis stage 1 (ISO/IEC 14496-3 §4.4/§4.6): the
//! parts of the decode chain that do not need the normative
//! Huffman tables, landed and verified ahead of them.
//!
//! What is real here:
//! - `raw_data_block` element walk (SCE/CPE/LFE/DSE/PCE/FIL/END)
//!   with `ics_info` (window sequence/shape, `max_sfb`, short-
//!   window grouping), CPE common-window `ms_mask`/`ms_used`,
//!   and `section_data` (per-group section codebooks and lengths,
//!   validated to tile `max_sfb` exactly). Parsing stops at
//!   `scale_factor_data` of the first channel element and says
//!   so in [`FrameStructure::stopped_at`]: the scalefactor and
//!   spectral Huffman codebooks (ISO tables 4.A.1-4.A.12) and
//!   the scalefactor-band offset tables are the missing stage,
//!   so no PCM is produced and [`crate::aac::AacDecoder`] stays
//!   indexed-only. Coupling channel elements and Main-profile
//!   prediction / LTP data are honest `Unsupported`, never
//!   guessed at.
//! - Inverse quantization (`requantize_value`:
//!   `sign(q) * |q|^(4/3) * 2^(0.25 * (sf - 100))`), mid/side
//!   stereo over a coefficient range, and the intensity-stereo
//!   scale, as pure transforms ready for the spectral stage.
//! - The synthesis filterbank: sine and Kaiser-Bessel-derived
//!   (KBD, alpha 4 long / 6 short) windows for all four window
//!   sequences with previous-shape left halves, IMDCT
//!   (1024/128) and overlap-add state per channel. Verified by
//!   perfect reconstruction: forward MDCT (test-only) through
//!   long/start/eight-short/stop sequences with sine<->KBD shape
//!   changes reconstructs the input to float precision.
//!
//! Fixture evidence: `tests/fixtures/tone-aac-lc-{stereo,mono}.aac`
//! are FFmpeg 8.1.2 (`-c:a aac`, ADTS) encodes of a documented
//! synthetic signal (see the fixture test); every frame's
//! structure parses, covering all four window sequences, both
//! window shapes, MS masks and PNS (codebook 13) sections.

use crate::decoder::{DecodeError, DecodeResult};

// ------------------------------------------------------------------
// Bit reader
// ------------------------------------------------------------------

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize, // bit position
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn bits_read(&self) -> usize {
        self.pos
    }
    fn get(&mut self, n: usize) -> DecodeResult<u32> {
        let mut value = 0u32;
        for _ in 0..n {
            let byte = self.data.get(self.pos / 8).ok_or_else(|| {
                DecodeError::Invalid("AAC raw_data_block runs past frame payload".into())
            })?;
            value = (value << 1) | ((byte >> (7 - (self.pos % 8))) & 1) as u32;
            self.pos += 1;
        }
        Ok(value)
    }
    fn flag(&mut self) -> DecodeResult<bool> {
        Ok(self.get(1)? != 0)
    }
    fn byte_align(&mut self) {
        self.pos = self.pos.div_ceil(8) * 8;
    }
    fn skip_bytes(&mut self, count: usize) -> DecodeResult<()> {
        for _ in 0..count {
            self.get(8)?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------
// raw_data_block structure
// ------------------------------------------------------------------

/// `window_sequence` from `ics_info`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowSequence {
    OnlyLong,
    LongStart,
    EightShort,
    LongStop,
}

impl WindowSequence {
    pub fn label(&self) -> &'static str {
        match self {
            WindowSequence::OnlyLong => "only long",
            WindowSequence::LongStart => "long start",
            WindowSequence::EightShort => "eight short",
            WindowSequence::LongStop => "long stop",
        }
    }
    pub fn is_short(&self) -> bool {
        matches!(self, WindowSequence::EightShort)
    }
}

/// `window_shape` from `ics_info`: 0 = sine, 1 = KBD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowShape {
    Sine,
    Kbd,
}

/// Parsed `ics_info` (ISO/IEC 14496-3 §4.4.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IcsInfo {
    pub window_sequence: WindowSequence,
    pub window_shape: WindowShape,
    pub max_sfb: u8,
    pub num_window_groups: u8,
    /// Short-window group lengths; only the first
    /// `num_window_groups` entries are meaningful and they sum
    /// to 8. Long windows report one group of length 1.
    pub window_group_lengths: [u8; 8],
    /// Main-profile predictor / LTP data follows `ics_info`.
    /// Parsing refuses it as `Unsupported` (see module docs).
    pub prediction_present: bool,
}

/// One `section_data` section: `len_sfb` consecutive scalefactor
/// bands in one window group sharing a Huffman codebook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AacSection {
    pub group: u8,
    /// 0 = zero, 1..=11 = spectral codebooks, 13 = PNS noise,
    /// 14/15 = intensity stereo (negative/positive phase).
    pub codebook: u8,
    pub start_sfb: u8,
    pub len_sfb: u8,
}

/// Friendly name for a section codebook value.
pub fn section_codebook_label(codebook: u8) -> &'static str {
    match codebook {
        0 => "zero",
        1..=11 => "spectral Huffman",
        12 => "reserved",
        13 => "PNS noise",
        14 => "intensity (negative)",
        15 => "intensity",
        _ => "invalid",
    }
}

/// First-channel structure of an SCE/CPE/LFE element, up to
/// (not including) `scale_factor_data`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelStructure {
    pub global_gain: u8,
    pub ics: IcsInfo,
    pub sections: Vec<AacSection>,
}

/// `program_config_element` summary (channel layout for
/// channel_configuration 0 streams).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramConfig {
    pub element_instance_tag: u8,
    pub profile: u8,
    pub sampling_frequency_index: u8,
    pub front_elements: u8,
    pub side_elements: u8,
    pub back_elements: u8,
    pub lfe_elements: u8,
    pub assoc_data_elements: u8,
    pub valid_cc_elements: u8,
    /// Total channels implied by the element lists
    /// (pair elements count twice, LFE once).
    pub channels: u16,
    pub comment: Vec<u8>,
}

/// One element of a `raw_data_block`, as far as it can be
/// parsed without the Huffman tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AacElement {
    SingleChannel {
        tag: u8,
        channel: ChannelStructure,
    },
    ChannelPair {
        tag: u8,
        common_window: bool,
        /// Shared `ics_info` when `common_window` is set.
        ics: Option<IcsInfo>,
        /// 0 = no MS, 1 = per-band `ms_used`, 2 = all bands MS.
        ms_mask_present: u8,
        /// Per group/band MS flags when `ms_mask_present == 1`
        /// (`num_window_groups * max_sfb` entries).
        ms_used: Vec<bool>,
        /// Left channel up to `scale_factor_data`. The right
        /// channel follows the left channel's scalefactor and
        /// spectral data, so it is unreachable until the
        /// Huffman stage lands.
        first_channel: ChannelStructure,
    },
    Lfe {
        tag: u8,
        channel: ChannelStructure,
    },
    DataStream {
        tag: u8,
        byte_align: bool,
        count: usize,
    },
    ProgramConfig(ProgramConfig),
    Fill {
        count: usize,
        extension_type: Option<u8>,
    },
    End,
}

/// Where structure parsing stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureStop {
    /// Reached `scale_factor_data` of the first channel
    /// element; the Huffman tables are needed from here.
    ScalefactorData,
    /// An END element terminated the block (no channel data,
    /// e.g. a fill-only priming frame).
    EndElement,
}

/// Parsed structure of one AAC raw data block (one ADTS frame
/// payload, or one MP4 sample).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameStructure {
    pub elements: Vec<AacElement>,
    pub bits_consumed: usize,
    pub payload_bits: usize,
    pub stopped_at: StructureStop,
}

fn parse_ics_info(reader: &mut BitReader) -> DecodeResult<IcsInfo> {
    let _ics_reserved = reader.get(1)?;
    let window_sequence = match reader.get(2)? {
        0 => WindowSequence::OnlyLong,
        1 => WindowSequence::LongStart,
        2 => WindowSequence::EightShort,
        _ => WindowSequence::LongStop,
    };
    let window_shape = if reader.flag()? {
        WindowShape::Kbd
    } else {
        WindowShape::Sine
    };
    let mut window_group_lengths = [0u8; 8];
    let (max_sfb, num_window_groups, prediction_present);
    if window_sequence.is_short() {
        max_sfb = reader.get(4)? as u8;
        // scale_factor_grouping: 7 bits; a set bit extends the
        // current group, a clear bit starts a new one.
        window_group_lengths[0] = 1;
        let mut group = 0usize;
        for _ in 0..7 {
            if reader.flag()? {
                window_group_lengths[group] += 1;
            } else {
                group += 1;
                window_group_lengths[group] = 1;
            }
        }
        num_window_groups = (group + 1) as u8;
        prediction_present = false;
    } else {
        max_sfb = reader.get(6)? as u8;
        window_group_lengths[0] = 1;
        num_window_groups = 1;
        prediction_present = reader.flag()?;
    }
    Ok(IcsInfo {
        window_sequence,
        window_shape,
        max_sfb,
        num_window_groups,
        window_group_lengths,
        prediction_present,
    })
}

fn parse_section_data(reader: &mut BitReader, ics: &IcsInfo) -> DecodeResult<Vec<AacSection>> {
    // sect_cb is 4 bits for both window kinds; the section
    // length escape increment is 3 bits (short, escape 7) or
    // 5 bits (long, escape 31).
    let (incr_bits, escape) = if ics.window_sequence.is_short() {
        (3usize, 7u32)
    } else {
        (5usize, 31u32)
    };
    let mut sections = Vec::new();
    for group in 0..ics.num_window_groups {
        let mut sfb = 0u32;
        while sfb < ics.max_sfb as u32 {
            let codebook = reader.get(4)? as u8;
            if codebook == 12 {
                return Err(DecodeError::Invalid(
                    "AAC section uses reserved codebook 12".into(),
                ));
            }
            let mut len = 0u32;
            loop {
                let incr = reader.get(incr_bits)?;
                len += incr;
                if incr != escape {
                    break;
                }
                if len > ics.max_sfb as u32 {
                    return Err(DecodeError::Invalid(
                        "AAC section length escape overruns max_sfb".into(),
                    ));
                }
            }
            if len == 0 || sfb + len > ics.max_sfb as u32 {
                return Err(DecodeError::Invalid(format!(
                    "AAC section length {len} at band {sfb} does not tile max_sfb {}",
                    ics.max_sfb
                )));
            }
            sections.push(AacSection {
                group,
                codebook,
                start_sfb: sfb as u8,
                len_sfb: len as u8,
            });
            sfb += len;
        }
    }
    Ok(sections)
}

/// `individual_channel_stream` up to `scale_factor_data`.
/// `shared_ics` is the CPE common-window `ics_info` when set.
fn parse_channel_structure(
    reader: &mut BitReader,
    shared_ics: Option<IcsInfo>,
) -> DecodeResult<ChannelStructure> {
    let global_gain = reader.get(8)? as u8;
    let ics = match shared_ics {
        Some(ics) => ics,
        None => parse_ics_info(reader)?,
    };
    if ics.prediction_present {
        return Err(DecodeError::Unsupported(
            "AAC Main predictor / LTP data is not implemented".into(),
        ));
    }
    let sections = parse_section_data(reader, &ics)?;
    Ok(ChannelStructure {
        global_gain,
        ics,
        sections,
    })
}

fn parse_program_config(reader: &mut BitReader, tag: u8) -> DecodeResult<ProgramConfig> {
    let profile = reader.get(2)? as u8;
    let sampling_frequency_index = reader.get(4)? as u8;
    let front_elements = reader.get(4)? as u8;
    let side_elements = reader.get(4)? as u8;
    let back_elements = reader.get(4)? as u8;
    let lfe_elements = reader.get(2)? as u8;
    let assoc_data_elements = reader.get(3)? as u8;
    let valid_cc_elements = reader.get(4)? as u8;
    if reader.flag()? {
        reader.get(4)?; // mono_mixdown_element_number
    }
    if reader.flag()? {
        reader.get(4)?; // stereo_mixdown_element_number
    }
    if reader.flag()? {
        reader.get(2)?; // matrix_mixdown_idx
        reader.get(1)?; // pseudo_surround_enable
    }
    let mut channels = 0u16;
    for count in [front_elements, side_elements, back_elements] {
        for _ in 0..count {
            let is_cpe = reader.flag()?;
            reader.get(4)?; // element_instance_tag
            channels += if is_cpe { 2 } else { 1 };
        }
    }
    for _ in 0..lfe_elements {
        reader.get(4)?;
        channels += 1;
    }
    for _ in 0..assoc_data_elements {
        reader.get(4)?;
    }
    for _ in 0..valid_cc_elements {
        reader.get(1)?; // cc_element_is_ind_sw
        reader.get(4)?;
    }
    reader.byte_align();
    let comment_len = reader.get(8)? as usize;
    let mut comment = Vec::with_capacity(comment_len);
    for _ in 0..comment_len {
        comment.push(reader.get(8)? as u8);
    }
    Ok(ProgramConfig {
        element_instance_tag: tag,
        profile,
        sampling_frequency_index,
        front_elements,
        side_elements,
        back_elements,
        lfe_elements,
        assoc_data_elements,
        valid_cc_elements,
        channels,
        comment,
    })
}

/// Parse the structure of one AAC raw data block: walk elements
/// until the first channel element's `scale_factor_data` (the
/// Huffman stage) or an END element. Fill, data-stream and
/// program-config elements before the channel element are
/// fully consumed, so encoder-tag fill frames parse cleanly.
pub fn parse_raw_data_block(payload: &[u8]) -> DecodeResult<FrameStructure> {
    let mut reader = BitReader::new(payload);
    let mut elements = Vec::new();
    let stopped_at = loop {
        let id = reader.get(3)?;
        match id {
            0 | 3 => {
                // SCE / LFE
                let tag = reader.get(4)? as u8;
                let channel = parse_channel_structure(&mut reader, None)?;
                elements.push(if id == 0 {
                    AacElement::SingleChannel { tag, channel }
                } else {
                    AacElement::Lfe { tag, channel }
                });
                break StructureStop::ScalefactorData;
            }
            1 => {
                // CPE
                let tag = reader.get(4)? as u8;
                let common_window = reader.flag()?;
                let (ics, ms_mask_present, ms_used) = if common_window {
                    let ics = parse_ics_info(&mut reader)?;
                    if ics.prediction_present {
                        return Err(DecodeError::Unsupported(
                            "AAC Main predictor / LTP data is not implemented".into(),
                        ));
                    }
                    let ms_mask_present = reader.get(2)? as u8;
                    if ms_mask_present == 3 {
                        return Err(DecodeError::Invalid(
                            "AAC ms_mask_present value 3 is reserved".into(),
                        ));
                    }
                    let mut ms_used = Vec::new();
                    if ms_mask_present == 1 {
                        for _ in 0..ics.num_window_groups as usize * ics.max_sfb as usize {
                            ms_used.push(reader.flag()?);
                        }
                    }
                    (Some(ics), ms_mask_present, ms_used)
                } else {
                    (None, 0, Vec::new())
                };
                let first_channel = parse_channel_structure(&mut reader, ics)?;
                elements.push(AacElement::ChannelPair {
                    tag,
                    common_window,
                    ics,
                    ms_mask_present,
                    ms_used,
                    first_channel,
                });
                break StructureStop::ScalefactorData;
            }
            2 => {
                return Err(DecodeError::Unsupported(
                    "AAC coupling channel element (CCE) is not implemented".into(),
                ));
            }
            4 => {
                // DSE
                let tag = reader.get(4)? as u8;
                let byte_align = reader.flag()?;
                let mut count = reader.get(8)? as usize;
                if count == 255 {
                    count += reader.get(8)? as usize;
                }
                if byte_align {
                    reader.byte_align();
                }
                reader.skip_bytes(count)?;
                elements.push(AacElement::DataStream {
                    tag,
                    byte_align,
                    count,
                });
            }
            5 => {
                let tag = reader.get(4)? as u8;
                let config = parse_program_config(&mut reader, tag)?;
                elements.push(AacElement::ProgramConfig(config));
            }
            6 => {
                // FIL has no element_instance_tag.
                let mut count = reader.get(4)? as usize;
                if count == 15 {
                    count += reader.get(8)? as usize - 1;
                }
                let extension_type = if count > 0 {
                    let ext = reader.get(4)? as u8;
                    // Remaining count-1 bytes plus the fill
                    // nibble complete the element.
                    reader.get(4)?;
                    reader.skip_bytes(count - 1)?;
                    Some(ext)
                } else {
                    None
                };
                elements.push(AacElement::Fill {
                    count,
                    extension_type,
                });
            }
            _ => {
                elements.push(AacElement::End);
                break StructureStop::EndElement;
            }
        }
        if elements.len() > 64 {
            return Err(DecodeError::Invalid(
                "AAC raw_data_block has implausibly many elements".into(),
            ));
        }
    };
    Ok(FrameStructure {
        elements,
        bits_consumed: reader.bits_read(),
        payload_bits: payload.len() * 8,
        stopped_at,
    })
}

// ------------------------------------------------------------------
// Inverse quantization and stereo tools (pure transforms)
// ------------------------------------------------------------------

/// Inverse-quantize one spectral coefficient:
/// `sign(q) * |q|^(4/3) * 2^(0.25 * (scalefactor - 100))`.
pub fn requantize_value(quantized: i32, scalefactor: i32) -> f32 {
    if quantized == 0 {
        return 0.0;
    }
    let magnitude = (quantized.unsigned_abs() as f64).powf(4.0 / 3.0);
    let gain = 2f64.powf(0.25 * (scalefactor as f64 - 100.0));
    (quantized.signum() as f64 * magnitude * gain) as f32
}

/// Mid/side stereo over a coefficient range: the coded pair is
/// (mid, side); `left = mid + side`, `right = mid - side`.
/// Ranges are clamped to the shorter channel.
pub fn apply_ms_range(left: &mut [f32], right: &mut [f32], range: std::ops::Range<usize>) {
    let end = range.end.min(left.len()).min(right.len());
    for i in range.start.min(end)..end {
        let (mid, side) = (left[i], right[i]);
        left[i] = mid + side;
        right[i] = mid - side;
    }
}

/// Intensity-stereo scale for a band: `2^(-0.5 * is_position)`,
/// negated for codebook 14 (negative phase). The right channel
/// of an intensity band is `left * intensity_scale(..)`.
pub fn intensity_scale(is_position: i32, negative_phase: bool) -> f32 {
    let scale = 2f32.powf(-0.5 * is_position as f32);
    if negative_phase {
        -scale
    } else {
        scale
    }
}

// ------------------------------------------------------------------
// Synthesis filterbank: windows, IMDCT, overlap-add
// ------------------------------------------------------------------

/// Modified Bessel function I0 by its power series; used for
/// the KBD window kernel.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let mut k = 1u32;
    loop {
        term *= (x / 2.0) * (x / 2.0) / (k as f64 * k as f64);
        sum += term;
        k += 1;
        if term < 1e-18 * sum || k > 200 {
            break;
        }
    }
    sum
}

/// Full window of length `2 * n` for one shape. `alpha` is the
/// KBD parameter (4 long, 6 short); ignored for sine.
fn shape_window(n: usize, shape: WindowShape, alpha: f64) -> Vec<f32> {
    let mut w = vec![0f32; 2 * n];
    match shape {
        WindowShape::Sine => {
            for (i, slot) in w.iter_mut().enumerate() {
                *slot = (std::f64::consts::PI / (2.0 * n as f64) * (i as f64 + 0.5)).sin() as f32;
            }
        }
        WindowShape::Kbd => {
            // Kernel f(i) = I0(pi*alpha*sqrt(1-((i-n/2)/(n/2))^2))
            // / I0(pi*alpha) for i in 0..=n; the rising half is
            // sqrt of its normalised cumulative sum.
            let denom = bessel_i0(std::f64::consts::PI * alpha);
            let kernel: Vec<f64> = (0..=n)
                .map(|i| {
                    let r = (i as f64 - n as f64 / 2.0) / (n as f64 / 2.0);
                    bessel_i0(std::f64::consts::PI * alpha * (1.0 - r * r).max(0.0).sqrt()) / denom
                })
                .collect();
            let total: f64 = kernel.iter().sum();
            let mut acc = 0.0f64;
            for i in 0..n {
                acc += kernel[i];
                w[i] = (acc / total).sqrt() as f32;
            }
            for i in 0..n {
                w[2 * n - 1 - i] = w[i];
            }
        }
    }
    w
}

/// The 2048-sample synthesis window for one frame. The left
/// half uses `prev_shape` (the previous frame's shape, so it
/// complements that frame's right half); the right half uses
/// this frame's `shape`. Eight-short frames have no single
/// window; [`Filterbank`] places their short windows
/// individually.
fn long_frame_window(
    sequence: WindowSequence,
    prev_shape: WindowShape,
    shape: WindowShape,
) -> Vec<f32> {
    let prev_long = shape_window(1024, prev_shape, 4.0);
    let cur_long = shape_window(1024, shape, 4.0);
    let mut w = vec![0f32; 2048];
    match sequence {
        WindowSequence::OnlyLong => {
            w[..1024].copy_from_slice(&prev_long[..1024]);
            w[1024..].copy_from_slice(&cur_long[1024..]);
        }
        WindowSequence::LongStart => {
            let cur_short = shape_window(128, shape, 6.0);
            w[..1024].copy_from_slice(&prev_long[..1024]);
            w[1024..1472].fill(1.0);
            w[1472..1600].copy_from_slice(&cur_short[128..]);
        }
        WindowSequence::LongStop => {
            let prev_short = shape_window(128, prev_shape, 6.0);
            w[448..576].copy_from_slice(&prev_short[..128]);
            w[576..1024].fill(1.0);
            w[1024..].copy_from_slice(&cur_long[1024..]);
        }
        WindowSequence::EightShort => {
            // Not a single window; Filterbank places eight
            // short windows. Return zeros to make misuse loud
            // in tests rather than silently wrong audio.
        }
    }
    w
}

/// Cosine table for the IMDCT kernel
/// `cos((pi/N)(n + 1/2 + N/2)(k + 1/2))`, evaluated as
/// `cos(2*pi*((2n+1+N)(2k+1) mod 8N) / 8N)` so one `8N`-entry
/// table serves every (n, k) pair.
fn imdct_cos_table(n: usize) -> Vec<f32> {
    (0..8 * n)
        .map(|j| (2.0 * std::f64::consts::PI * j as f64 / (8 * n) as f64).cos() as f32)
        .collect()
}

/// IMDCT of `coeffs` (length N) into `out` (length 2N),
/// scaled by `2/N` for perfect reconstruction with the
/// analysis MDCT under the AAC windows.
fn imdct(coeffs: &[f32], out: &mut [f32], cos_table: &[f32]) {
    let n = coeffs.len();
    debug_assert_eq!(out.len(), 2 * n);
    debug_assert_eq!(cos_table.len(), 8 * n);
    let mask = 8 * n - 1; // 8N is a power of two for N=128/1024
    let scale = 2.0 / n as f32;
    for (idx, slot) in out.iter_mut().enumerate() {
        let a = 2 * idx + 1 + n;
        let mut acc = 0f32;
        for (k, &x) in coeffs.iter().enumerate() {
            if x != 0.0 {
                acc += x * cos_table[(a * (2 * k + 1)) & mask];
            }
        }
        *slot = scale * acc;
    }
}

/// Per-channel AAC synthesis filterbank state: previous
/// window shape and the 1024-sample overlap tail. Feed
/// requantized, tool-processed spectral coefficients frame by
/// frame; each call returns the next 1024 PCM samples. The
/// first frame's output overlaps against silence, matching
/// decoder priming behaviour (callers trim encoder delay).
pub struct Filterbank {
    prev_shape: WindowShape,
    overlap: [f32; 1024],
    cos_long: Vec<f32>,
    cos_short: Vec<f32>,
}

impl Default for Filterbank {
    fn default() -> Self {
        Self::new()
    }
}

impl Filterbank {
    pub fn new() -> Self {
        Self {
            prev_shape: WindowShape::Sine,
            overlap: [0.0; 1024],
            cos_long: imdct_cos_table(1024),
            cos_short: imdct_cos_table(128),
        }
    }

    /// Reset overlap and shape state (seek / stream restart).
    pub fn reset(&mut self) {
        self.prev_shape = WindowShape::Sine;
        self.overlap = [0.0; 1024];
    }

    /// Synthesize one frame. For long/start/stop sequences
    /// `coeffs` holds 1024 coefficients; for eight-short it
    /// holds 8 windows x 128 coefficients in window order
    /// (the deinterleaved layout, not the grouped bitstream
    /// layout). Returns 1024 PCM samples.
    pub fn process(
        &mut self,
        coeffs: &[f32],
        sequence: WindowSequence,
        shape: WindowShape,
    ) -> DecodeResult<[f32; 1024]> {
        let mut frame = [0f32; 2048];
        if sequence.is_short() {
            if coeffs.len() != 1024 {
                return Err(DecodeError::Invalid(format!(
                    "AAC eight-short frame needs 1024 coefficients, got {}",
                    coeffs.len()
                )));
            }
            let prev_short = shape_window(128, self.prev_shape, 6.0);
            let cur_short = shape_window(128, shape, 6.0);
            let mut block = [0f32; 256];
            for win in 0..8 {
                imdct(
                    &coeffs[win * 128..(win + 1) * 128],
                    &mut block,
                    &self.cos_short,
                );
                // First window's rising half complements the
                // previous long-start frame (prev_shape); all
                // other halves use this frame's shape.
                let offset = 448 + win * 128;
                for i in 0..256 {
                    let w = if win == 0 && i < 128 {
                        prev_short[i]
                    } else {
                        cur_short[i]
                    };
                    frame[offset + i] += block[i] * w;
                }
            }
        } else {
            if coeffs.len() != 1024 {
                return Err(DecodeError::Invalid(format!(
                    "AAC long frame needs 1024 coefficients, got {}",
                    coeffs.len()
                )));
            }
            imdct(coeffs, &mut frame, &self.cos_long);
            let window = long_frame_window(sequence, self.prev_shape, shape);
            for i in 0..2048 {
                frame[i] *= window[i];
            }
        }
        let mut out = [0f32; 1024];
        for i in 0..1024 {
            out[i] = frame[i] + self.overlap[i];
        }
        self.overlap.copy_from_slice(&frame[1024..]);
        self.prev_shape = shape;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aac::AdtsIndex;

    // Fixture provenance: synthetic 0.5 s, 44.1 kHz signal
    // (220->550 Hz chirp + 1320 Hz tone at 0.45/0.20 amplitude,
    // decaying click every 0.1 s to force short windows, seeded
    // noise burst at 0.30-0.35 s; right channel amplitude-
    // modulated), written as 16-bit WAV and encoded with
    // FFmpeg 8.1.2: `ffmpeg -i in.wav -c:a aac -b:a 96k -f adts`
    // (stereo) and `-ac 1 -b:a 64k` (mono). Frame 0 of each is
    // the encoder's FIL-tag priming frame ("Lavc62.28.102").
    const STEREO_FIXTURE: &[u8] = include_bytes!("../tests/fixtures/tone-aac-lc-stereo.aac");
    const MONO_FIXTURE: &[u8] = include_bytes!("../tests/fixtures/tone-aac-lc-mono.aac");

    fn structures(data: &[u8]) -> Vec<FrameStructure> {
        let index = AdtsIndex::parse(data).unwrap();
        index
            .frames()
            .iter()
            .map(|frame| {
                parse_raw_data_block(&data[frame.payload_range()])
                    .unwrap_or_else(|e| panic!("frame at {}: {e:?}", frame.offset))
            })
            .collect()
    }

    #[test]
    fn ffmpeg_stereo_fixture_structure() {
        let frames = structures(STEREO_FIXTURE);
        assert_eq!(frames.len(), 23);
        // Priming frame: FIL encoder tag, then CPE.
        assert!(matches!(
            frames[0].elements[0],
            AacElement::Fill {
                extension_type: Some(0),
                ..
            }
        ));
        let mut sequences = [0usize; 4];
        let mut shapes = [0usize; 2];
        let mut ms_masks = [0usize; 3];
        let mut codebooks = [0usize; 16];
        for frame in &frames {
            assert_eq!(frame.stopped_at, StructureStop::ScalefactorData);
            let pair = frame
                .elements
                .iter()
                .find_map(|e| match e {
                    AacElement::ChannelPair { .. } => Some(e),
                    _ => None,
                })
                .expect("every frame carries a CPE");
            let AacElement::ChannelPair {
                common_window,
                ics,
                ms_mask_present,
                ms_used,
                first_channel,
                ..
            } = pair
            else {
                unreachable!()
            };
            assert!(*common_window, "ffmpeg writes common-window CPEs");
            let ics = ics.unwrap();
            assert_eq!(ics, first_channel.ics);
            sequences[ics.window_sequence as usize] += 1;
            shapes[ics.window_shape as usize] += 1;
            ms_masks[*ms_mask_present as usize] += 1;
            if *ms_mask_present == 1 {
                assert_eq!(
                    ms_used.len(),
                    ics.num_window_groups as usize * ics.max_sfb as usize
                );
            }
            // Sections tile max_sfb per group (parser-enforced)
            // and use only real codebooks.
            for section in &first_channel.sections {
                assert_ne!(section.codebook, 12);
                codebooks[section.codebook as usize] += section.len_sfb as usize;
            }
            assert!(frame.bits_consumed < frame.payload_bits);
        }
        // Clicks force the full long->start->short->stop cycle;
        // both window shapes appear.
        assert!(sequences.iter().all(|&n| n > 0), "{sequences:?}");
        assert!(shapes.iter().all(|&n| n > 0), "{shapes:?}");
        assert!(ms_masks[1] > 0, "per-band MS masks present");
        assert!(codebooks[13] > 0, "PNS noise sections present");
        assert!(codebooks[11] > 0, "escape codebook sections present");
    }

    #[test]
    fn ffmpeg_mono_fixture_structure() {
        let frames = structures(MONO_FIXTURE);
        assert_eq!(frames.len(), 23);
        let mut sequences = [0usize; 4];
        for frame in &frames {
            let sce = frame
                .elements
                .iter()
                .find_map(|e| match e {
                    AacElement::SingleChannel { channel, .. } => Some(channel),
                    _ => None,
                })
                .expect("every frame carries an SCE");
            sequences[sce.ics.window_sequence as usize] += 1;
            assert!(sce.ics.max_sfb > 0);
        }
        assert!(sequences.iter().all(|&n| n > 0), "{sequences:?}");
    }

    /// Bit-pack fields for spec-built raw data blocks.
    fn pack(fields: &[(u32, usize)]) -> Vec<u8> {
        let mut bits: Vec<u8> = Vec::new();
        for &(value, width) in fields {
            for i in (0..width).rev() {
                bits.push(((value >> i) & 1) as u8);
            }
        }
        let mut out = vec![0u8; bits.len().div_ceil(8)];
        for (i, bit) in bits.iter().enumerate() {
            out[i / 8] |= bit << (7 - (i % 8));
        }
        out
    }

    #[test]
    fn spec_built_elements_and_honest_refusals() {
        // FIL (count 2: extension+nibble byte + 1 fill byte),
        // DSE (tag 1, align, 3 bytes), SCE max_sfb=0, built as
        // one bitstream.
        let mut fields = vec![
            (6, 3),
            (2, 4),
            (0, 4),
            (0, 4),
            (0xAB, 8), // FIL done (count=2 bytes)
            (4, 3),
            (1, 4),
            (1, 1),
            (3, 8), // DSE tag/align/count; align pads to byte
        ];
        // Current length: 3+4+4+4+8+3+4+1+8 = 39 bits; align
        // inserts 1 pad bit, then 3 data bytes.
        fields.push((0, 1));
        fields.push((0x112233, 24));
        fields.extend([
            (0, 3),   // SCE
            (0, 4),   // tag
            (100, 8), // global_gain
            (0, 1),   // ics_reserved
            (0, 2),   // only long
            (1, 1),   // KBD shape
            (0, 6),   // max_sfb = 0: no sections
            (0, 1),   // predictor_present
        ]);
        let payload = pack(&fields);
        let structure = parse_raw_data_block(&payload).unwrap();
        assert_eq!(structure.elements.len(), 3);
        assert!(matches!(
            structure.elements[0],
            AacElement::Fill { count: 2, .. }
        ));
        assert!(matches!(
            structure.elements[1],
            AacElement::DataStream { count: 3, .. }
        ));
        let AacElement::SingleChannel { channel, .. } = &structure.elements[2] else {
            panic!("expected SCE, got {:?}", structure.elements[2]);
        };
        assert_eq!(channel.global_gain, 100);
        assert_eq!(channel.ics.window_shape, WindowShape::Kbd);
        assert!(channel.sections.is_empty());
        assert_eq!(structure.stopped_at, StructureStop::ScalefactorData);

        // END-only block.
        let structure = parse_raw_data_block(&pack(&[(7, 3)])).unwrap();
        assert_eq!(structure.stopped_at, StructureStop::EndElement);

        // CCE is an honest Unsupported, predictor data too.
        match parse_raw_data_block(&pack(&[(2, 3), (0, 4)])) {
            Err(DecodeError::Unsupported(m)) => assert!(m.contains("coupling"), "{m}"),
            other => panic!("expected CCE Unsupported, got {other:?}"),
        }
        let predictor = pack(&[
            (0, 3),
            (0, 4),
            (100, 8),
            (0, 1),
            (0, 2),
            (0, 1),
            (10, 6),
            (1, 1), // predictor_present
        ]);
        match parse_raw_data_block(&predictor) {
            Err(DecodeError::Unsupported(m)) => assert!(m.contains("predictor"), "{m}"),
            other => panic!("expected predictor Unsupported, got {other:?}"),
        }

        // Reserved section codebook and non-tiling sections
        // are Invalid, truncated payloads error, never panic.
        let reserved = pack(&[
            (0, 3),
            (0, 4),
            (100, 8),
            (0, 1),
            (0, 2),
            (0, 1),
            (4, 6),  // max_sfb
            (0, 1),  // predictor
            (12, 4), // reserved codebook
            (4, 5),  // section length
        ]);
        assert!(matches!(
            parse_raw_data_block(&reserved),
            Err(DecodeError::Invalid(_))
        ));
        assert!(parse_raw_data_block(&[]).is_err());
        assert!(parse_raw_data_block(&[0x21]).is_err());
    }

    #[test]
    fn pce_layout_and_channels() {
        // PCE: stereo front pair + mono back + LFE = 4 channels,
        // comment "hi".
        let mut fields = vec![
            (5, 3),
            (0, 4), // tag
            (1, 2), // profile LC
            (4, 4), // 44.1 kHz
            (1, 4), // front elements
            (0, 4), // side
            (1, 4), // back
            (1, 2), // lfe
            (0, 3), // assoc
            (0, 4), // valid cc
            (0, 1), // mono mixdown
            (0, 1), // stereo mixdown
            (0, 1), // matrix mixdown
            (1, 1),
            (0, 4), // front: CPE tag 0
            (0, 1),
            (1, 4), // back: SCE tag 1
            (2, 4), // LFE tag 2
        ];
        // Bits so far: 3+4+2+4+4+4+4+2+3+4+1+1+1+5+5+4 = 51;
        // byte_align pads 5 bits before the comment length.
        fields.push((0, 5));
        fields.push((2, 8));
        fields.push((u32::from_be_bytes([0, 0, b'h', b'i']), 16));
        fields.push((7, 3)); // END
        let structure = parse_raw_data_block(&pack(&fields)).unwrap();
        let AacElement::ProgramConfig(config) = &structure.elements[0] else {
            panic!("expected PCE, got {:?}", structure.elements[0]);
        };
        assert_eq!(config.channels, 4);
        assert_eq!(config.comment, b"hi");
        assert_eq!(structure.stopped_at, StructureStop::EndElement);
    }

    #[test]
    fn structure_parse_never_panics_on_mutation() {
        let index = AdtsIndex::parse(STEREO_FIXTURE).unwrap();
        let frame = index.frames()[5];
        let payload = &STEREO_FIXTURE[frame.payload_range()];
        // Every truncation.
        for end in 0..payload.len() {
            let _ = parse_raw_data_block(&payload[..end]);
        }
        // Strided single-byte mutations.
        let mut mutated = payload.to_vec();
        for i in (0..payload.len()).step_by(3) {
            for mask in [0xFFu8, 0x55, 0x01] {
                mutated[i] ^= mask;
                let _ = parse_raw_data_block(&mutated);
                mutated[i] ^= mask;
            }
        }
    }

    #[test]
    fn requantize_ms_and_intensity_values() {
        assert_eq!(requantize_value(0, 100), 0.0);
        assert_eq!(requantize_value(1, 100), 1.0);
        assert_eq!(requantize_value(-1, 100), -1.0);
        // |8|^(4/3) = 16; sf 104 doubles the gain.
        assert!((requantize_value(8, 100) - 16.0).abs() < 1e-6);
        assert!((requantize_value(8, 104) - 32.0).abs() < 1e-6);
        assert!((requantize_value(-27, 96) + 40.5).abs() < 1e-5);

        let mut left = [3.0f32, 1.0, 9.0];
        let mut right = [1.0f32, -1.0, 9.0];
        apply_ms_range(&mut left, &mut right, 0..2);
        assert_eq!(left, [4.0, 0.0, 9.0]);
        assert_eq!(right, [2.0, 2.0, 9.0]);
        // Out-of-range ranges clamp instead of panicking.
        apply_ms_range(&mut left, &mut right, 2..100);
        assert_eq!(left[2], 18.0);
        assert_eq!(right[2], 0.0);

        assert_eq!(intensity_scale(0, false), 1.0);
        assert!((intensity_scale(2, false) - 0.5).abs() < 1e-7);
        assert!((intensity_scale(2, true) + 0.5).abs() < 1e-7);
        assert_eq!(section_codebook_label(13), "PNS noise");
    }

    /// Forward MDCT (analysis) matching the IMDCT kernel, for
    /// perfect-reconstruction tests only.
    fn mdct(windowed: &[f32], coeffs: &mut [f32]) {
        let n = coeffs.len();
        for (k, slot) in coeffs.iter_mut().enumerate() {
            let mut acc = 0f64;
            for (idx, &x) in windowed.iter().enumerate() {
                let angle = std::f64::consts::PI / n as f64
                    * (idx as f64 + 0.5 + n as f64 / 2.0)
                    * (k as f64 + 0.5);
                acc += x as f64 * angle.cos();
            }
            *slot = acc as f32;
        }
    }

    #[test]
    fn filterbank_perfect_reconstruction_all_sequences() {
        // Deterministic pseudo-random signal, 10 frames.
        let mut state = 0x1234_5678u32;
        let signal: Vec<f32> = (0..12 * 1024)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 9) as f32 / (1 << 23) as f32 - 1.0
            })
            .collect();
        // Sequence/shape programme exercising every transition
        // incl. sine<->KBD shape changes. Frame 0 overlaps
        // silence (priming), so compare from frame 1 on; the
        // final frame flushes the tail.
        let programme = [
            (WindowSequence::OnlyLong, WindowShape::Sine),
            (WindowSequence::OnlyLong, WindowShape::Kbd),
            (WindowSequence::LongStart, WindowShape::Sine),
            (WindowSequence::EightShort, WindowShape::Kbd),
            (WindowSequence::LongStop, WindowShape::Sine),
            (WindowSequence::OnlyLong, WindowShape::Kbd),
            (WindowSequence::LongStart, WindowShape::Kbd),
            (WindowSequence::EightShort, WindowShape::Sine),
            (WindowSequence::LongStop, WindowShape::Kbd),
            (WindowSequence::OnlyLong, WindowShape::Sine),
        ];
        let mut filterbank = Filterbank::new();
        let mut prev_shape = WindowShape::Sine;
        let mut output: Vec<f32> = Vec::new();
        for (frame_idx, &(sequence, shape)) in programme.iter().enumerate() {
            let segment = &signal[frame_idx * 1024..frame_idx * 1024 + 2048];
            let mut coeffs = vec![0f32; 1024];
            if sequence.is_short() {
                let prev_short = shape_window(128, prev_shape, 6.0);
                let cur_short = shape_window(128, shape, 6.0);
                for win in 0..8 {
                    let offset = 448 + win * 128;
                    let windowed: Vec<f32> = (0..256)
                        .map(|i| {
                            let w = if win == 0 && i < 128 {
                                prev_short[i]
                            } else {
                                cur_short[i]
                            };
                            segment[offset + i] * w
                        })
                        .collect();
                    mdct(&windowed, &mut coeffs[win * 128..(win + 1) * 128]);
                }
            } else {
                let window = long_frame_window(sequence, prev_shape, shape);
                let windowed: Vec<f32> = segment.iter().zip(&window).map(|(x, w)| x * w).collect();
                mdct(&windowed, &mut coeffs);
            }
            let pcm = filterbank.process(&coeffs, sequence, shape).unwrap();
            output.extend_from_slice(&pcm);
            prev_shape = shape;
        }
        // Frames 1..9 (samples 1024..9216) reconstruct exactly;
        // frame 0 is priming against silence.
        let max_err = (1024..9 * 1024)
            .map(|i| (output[i] - signal[i]).abs())
            .fold(0f32, f32::max);
        assert!(max_err < 1e-4, "PR max error {max_err}");
        // Wrong coefficient counts are honest errors.
        assert!(filterbank
            .process(&[0.0; 512], WindowSequence::OnlyLong, WindowShape::Sine)
            .is_err());
        filterbank.reset();
        let silence = filterbank
            .process(&[0.0; 1024], WindowSequence::OnlyLong, WindowShape::Sine)
            .unwrap();
        assert!(silence.iter().all(|&x| x == 0.0));
    }

    #[test]
    fn windows_are_power_complementary() {
        for shape in [WindowShape::Sine, WindowShape::Kbd] {
            for (n, alpha) in [(1024usize, 4.0f64), (128, 6.0)] {
                let w = shape_window(n, shape, alpha);
                for i in 0..n {
                    let sum = w[i] * w[i] + w[i + n] * w[i + n];
                    assert!((sum - 1.0).abs() < 1e-5, "{shape:?} n={n} i={i} sum={sum}");
                }
            }
        }
    }
}
