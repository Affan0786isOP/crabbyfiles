//! Opus SILK/Hybrid LP-layer parsing, stage 1 (RFC 6716
//! §4.2.2–§4.2.7.5.1): config derivation, header bits (VAD +
//! LBRR flags), per-frame LBRR flags, stereo prediction
//! weights and mid-only flag, and the first SILK frame's
//! indices through frame type, subframe gains, and the
//! normalized-LSF stage-1 index.
//!
//! What is not here: LSF stage-2 residuals and reconstruction,
//! pitch/LTP parameters, excitation (shell) decoding, LPC/LTP
//! synthesis, stereo unmixing, resampling, and the Hybrid
//! CELT high band. Only the first SILK frame's indices are
//! reachable without excitation decoding, because every
//! later frame's indices follow the previous frame's
//! excitation in the range-coded stream. Nothing here makes
//! Opus `decodable()`; SILK/Hybrid PCM synthesis is still
//! missing and [`crate::ogg`] keeps saying so.
//!
//! Table provenance: every PDF below is transcribed from
//! RFC 6716 §4.2 (Tables 4, 6–14), the same normative-spec
//! source as the CELT tables in [`crate::celt`]. No reference
//! (BSD) or other implementation tables were copied. The
//! remaining SILK stages need the much larger LSF/LTP/
//! excitation tables (RFC Tables 15–52); whether to
//! transcribe those from the RFC or seek another provenance
//! is a coordinator decision, flagged like the AAC Huffman
//! tables.

use crate::celt::RangeDecoder;
use crate::decoder::{DecodeError, DecodeResult};
use crate::opus::OpusMode;

/// Decode one symbol from a PDF whose entries sum to 256.
/// Zero-probability symbols at either end are trimmed first:
/// their inverse-CDF entries would be 256 or repeat 0, which
/// [`RangeDecoder::icdf`]'s `u8` table cannot represent (the
/// frame-type and LBRR PDFs both start with a zero).
fn dec_pdf(dec: &mut RangeDecoder<'_>, pdf: &[u16]) -> usize {
    let first = pdf.iter().position(|p| *p > 0).unwrap_or(0);
    let last = pdf.iter().rposition(|p| *p > 0).unwrap_or(first);
    let mut icdf = Vec::with_capacity(last - first + 1);
    let mut acc = 256u16;
    for p in &pdf[first..=last] {
        acc -= p;
        icdf.push(acc as u8);
    }
    first + dec.icdf(&icdf, 8)
}

/// Per-frame LBRR flag PDFs (RFC Table 4), indexed by
/// frames-per-packet minus 2 (40 ms, then 60 ms). The symbol
/// is the flag bitmask, LSB = first 20 ms frame; symbol 0
/// has probability 0 when the header LBRR flag is set.
const LBRR_FLAGS_PDF: [&[u16]; 2] = [&[0, 53, 53, 150], &[0, 41, 20, 29, 41, 15, 28, 82]];

/// Stereo prediction weight PDFs (RFC Table 6): stage 1
/// jointly codes both weights' high parts, stages 2 and 3
/// code each weight's low part and interpolation offset.
const STEREO_STAGE1_PDF: [u16; 25] = [
    7, 2, 1, 1, 1, 10, 24, 8, 1, 1, 3, 23, 92, 23, 3, 1, 1, 8, 24, 10, 1, 1, 1, 2, 7,
];
const STEREO_STAGE2_PDF: [u16; 3] = [85, 86, 85];
const STEREO_STAGE3_PDF: [u16; 5] = [51, 51, 52, 51, 51];
/// Stereo weight table in Q13 (RFC Table 7); 16 entries so
/// indices 0..=14 can interpolate toward the next entry.
const STEREO_WEIGHTS_Q13: [i32; 16] = [
    -13732, -10050, -8266, -7526, -6500, -5000, -2950, -820, 820, 2950, 5000, 6500, 7526, 8266,
    10050, 13732,
];
/// Mid-only flag PDF (RFC Table 8): symbol 1 = side skipped.
const MID_ONLY_PDF: [u16; 2] = [192, 64];

/// Frame-type PDFs (RFC Table 9), indexed by VAD active.
/// Symbol = 2 * signal_type + quant_offset_type (Table 10).
const FRAME_TYPE_PDF: [[u16; 6]; 2] = [[26, 230, 0, 0, 0, 0], [0, 0, 24, 74, 148, 10]];

/// Independent gain MSB PDFs by signal type (RFC Table 11);
/// the 3 LSBs use the uniform PDF of Table 12.
const GAIN_MSB_PDF: [[u16; 8]; 3] = [
    [32, 112, 68, 29, 12, 1, 1, 1],
    [2, 17, 45, 60, 62, 47, 19, 4],
    [1, 3, 26, 71, 94, 50, 9, 2],
];
/// Delta gain PDF (RFC Table 13), symbols 0..=40.
const DELTA_GAIN_PDF: [u16; 41] = [
    6, 5, 11, 31, 132, 21, 8, 4, 3, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
];

/// LSF stage-1 PDFs (RFC Table 14), indexed
/// `[wideband][voiced]`; NB/MB share the order-10 tables,
/// WB/SWB/FB the order-16 tables. 32-entry codebook.
const LSF_STAGE1_PDF: [[[u16; 32]; 2]; 2] = [
    [
        [
            44, 34, 30, 19, 21, 12, 11, 3, 3, 2, 16, 2, 2, 1, 5, 2, 1, 3, 3, 1, 1, 2, 2, 2, 3, 1,
            9, 9, 2, 7, 2, 1,
        ],
        [
            1, 10, 1, 8, 3, 8, 8, 14, 13, 14, 1, 14, 12, 13, 11, 11, 12, 11, 10, 10, 11, 8, 9, 8,
            7, 8, 1, 1, 6, 1, 6, 5,
        ],
    ],
    [
        [
            31, 21, 3, 17, 1, 8, 17, 4, 1, 18, 16, 4, 2, 3, 1, 10, 1, 3, 16, 11, 16, 2, 2, 3, 2,
            11, 1, 4, 9, 8, 7, 3,
        ],
        [
            1, 4, 16, 5, 18, 11, 5, 14, 15, 1, 3, 12, 13, 14, 14, 6, 14, 12, 2, 6, 1, 12, 12, 11,
            10, 3, 10, 5, 1, 1, 1, 3,
        ],
    ],
];

/// SILK parameters derived from a TOC config (RFC 6716
/// Table 2 and §4.2.2). `None` for CELT configs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SilkConfig {
    pub mode: OpusMode,
    /// Audio bandwidth label: NB, MB, WB, SWB, or FB.
    pub bandwidth: &'static str,
    /// Internal SILK sample rate in Hz (8/12/16 kHz; Hybrid
    /// SILK always runs at 16 kHz).
    pub internal_rate: u32,
    /// Duration of one SILK frame in ms (10 or 20; 40/60 ms
    /// Opus frames carry 2/3 SILK frames of 20 ms).
    pub silk_frame_ms: u32,
    /// SILK frames per Opus frame (1, 2, or 3).
    pub frames_per_packet: usize,
    /// 5 ms subframes per SILK frame (2 or 4).
    pub subframes: usize,
    /// LPC order: 10 for NB/MB, 16 for WB and Hybrid.
    pub lpc_order: usize,
}

pub fn silk_config(config: u8) -> Option<SilkConfig> {
    let (bandwidth, internal_rate, lpc_order) = match config {
        0..=3 => ("NB", 8_000, 10),
        4..=7 => ("MB", 12_000, 10),
        8..=11 => ("WB", 16_000, 16),
        12..=13 => ("SWB", 16_000, 16),
        14..=15 => ("FB", 16_000, 16),
        _ => return None,
    };
    // Within each SILK bandwidth group the configs cycle
    // 10/20/40/60 ms; Hybrid has only 10/20 ms.
    let (silk_frame_ms, frames_per_packet) = match config % 4 {
        0 => (10, 1),
        1 => (20, 1),
        2 if config < 12 => (20, 2),
        _ if config < 12 => (20, 3),
        2 => (10, 1),
        _ => (20, 1),
    };
    Some(SilkConfig {
        mode: OpusMode::from_config(config),
        bandwidth,
        internal_rate,
        silk_frame_ms,
        frames_per_packet,
        subframes: if silk_frame_ms == 10 { 2 } else { 4 },
        lpc_order,
    })
}

/// Signal type of a SILK frame (RFC Table 10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SilkSignalType {
    Inactive,
    Unvoiced,
    Voiced,
}

/// Indices of the first SILK frame in an Opus frame, decoded
/// through the LSF stage-1 index. The range decoder stops
/// there; LSF stage-2 residuals follow in the stream.
#[derive(Clone, Debug, PartialEq)]
pub struct SilkFirstFrame {
    /// True when this is an LBRR (FEC) frame rather than a
    /// regular frame; LBRR frames precede regular frames.
    pub lbrr: bool,
    /// True when this frame is the side channel (only when a
    /// side LBRR frame is present without a mid LBRR frame).
    pub side_channel: bool,
    /// Stereo prediction weights in Q13 (mid frame of a
    /// stereo Opus frame only).
    pub stereo_weights_q13: Option<(i32, i32)>,
    /// Mid-only flag when signalled: `Some(true)` means the
    /// side frame is skipped for this interval.
    pub mid_only: Option<bool>,
    pub signal_type: SilkSignalType,
    /// Quantization offset type: false = low, true = high.
    pub quant_offset_high: bool,
    /// Per-subframe log gains, 0..=63 (RFC §4.2.7.4).
    pub log_gains: Vec<u8>,
    /// Per-subframe linear gains in Q16, dequantized exactly
    /// as RFC §4.2.7.4 specifies.
    pub gains_q16: Vec<i32>,
    /// Normalized-LSF stage-1 codebook index, 0..=31.
    pub lsf_stage1: usize,
}

/// Parsed SILK/Hybrid LP layer of one Opus frame (stage 1).
#[derive(Clone, Debug, PartialEq)]
pub struct SilkFrame {
    pub config: SilkConfig,
    pub stereo: bool,
    /// VAD flags per channel (mid, then side when stereo),
    /// one per SILK frame in the packet.
    pub vad: Vec<Vec<bool>>,
    /// Header LBRR flag per channel.
    pub lbrr_present: Vec<bool>,
    /// Per-frame LBRR bitmask per channel (bit i = LBRR
    /// frame for interval i); 0 when no LBRR.
    pub lbrr_flags: Vec<u8>,
    pub first_frame: SilkFirstFrame,
    /// Range-decoder bits consumed through the LSF stage-1
    /// index (`tell()`), against `frame_bits` total.
    pub bits_consumed: i32,
    pub frame_bits: usize,
}

/// `silk_log2lin` (RFC §4.2.7.4): approximate `2^(x/128)`.
fn log2lin(in_log_q7: i32) -> i32 {
    let i = in_log_q7 >> 7;
    let f = in_log_q7 & 127;
    (1 << i) + (((-174 * f * (128 - f)) >> 16) + f) * ((1 << i) >> 7)
}

fn gain_q16(log_gain: u8) -> i32 {
    log2lin(((0x1D1C71 * log_gain as i32) >> 16) + 2090)
}

/// Parse the LP layer of one SILK or Hybrid Opus frame.
/// `frame` is the frame payload after the TOC byte (one
/// entry of [`crate::opus::OpusPacket::frames`]).
///
/// For Hybrid frames the CELT high band shares the range
/// coder after the SILK layer; this parser reads only the
/// SILK prefix, which is identical either way.
///
/// Corrupt input cannot panic: the range decoder reads zero
/// bytes past the end (RFC §4.1), and every symbol here is
/// bounded by its PDF. Empty frames and CELT configs are
/// honest errors.
pub fn parse_silk_frame(config: u8, stereo: bool, frame: &[u8]) -> DecodeResult<SilkFrame> {
    let cfg = silk_config(config).ok_or_else(|| {
        DecodeError::Unsupported(format!("Opus config {config} is CELT, not SILK/Hybrid"))
    })?;
    if frame.is_empty() {
        return Err(DecodeError::Invalid("empty SILK frame".into()));
    }
    let channels = if stereo { 2 } else { 1 };
    let mut dec = RangeDecoder::new(frame);

    // Header bits (§4.2.3): per channel, one VAD bit per
    // SILK frame then the LBRR flag, all uniform binary.
    let mut vad = Vec::with_capacity(channels);
    let mut lbrr_present = Vec::with_capacity(channels);
    for _ in 0..channels {
        vad.push(
            (0..cfg.frames_per_packet)
                .map(|_| dec.bit_logp(1))
                .collect::<Vec<_>>(),
        );
        lbrr_present.push(dec.bit_logp(1));
    }
    // Per-frame LBRR flags (§4.2.4).
    let mut lbrr_flags = vec![0u8; channels];
    for ch in 0..channels {
        if lbrr_present[ch] {
            lbrr_flags[ch] = match cfg.frames_per_packet {
                1 => 1,
                2 => dec_pdf(&mut dec, LBRR_FLAGS_PDF[0]) as u8,
                _ => dec_pdf(&mut dec, LBRR_FLAGS_PDF[1]) as u8,
            };
        }
    }
    Ok(finish(
        cfg,
        stereo,
        frame,
        dec,
        vad,
        lbrr_present,
        lbrr_flags,
    ))
}

fn finish(
    cfg: SilkConfig,
    stereo: bool,
    frame: &[u8],
    mut dec: RangeDecoder<'_>,
    vad: Vec<Vec<bool>>,
    lbrr_present: Vec<bool>,
    lbrr_flags: Vec<u8>,
) -> SilkFrame {
    let channels = vad.len();
    // The first coded SILK frame is the interval-0 LBRR
    // frame when present (mid before side), else the
    // interval-0 regular mid frame (§4.2.5/§4.2.6).
    let lbrr_first = lbrr_flags.iter().any(|f| f & 1 != 0);
    let side_channel = lbrr_first && lbrr_flags[0] & 1 == 0;
    let active = lbrr_first || vad[usize::from(side_channel)][0];

    // Stereo weights + mid-only (§4.2.7.1/§4.2.7.2) precede
    // a mid frame; a side-only LBRR frame carries neither.
    let mut stereo_weights_q13 = None;
    let mut mid_only = None;
    if stereo && !side_channel {
        let n = dec_pdf(&mut dec, &STEREO_STAGE1_PDF);
        let i0 = dec_pdf(&mut dec, &STEREO_STAGE2_PDF);
        let i1 = dec_pdf(&mut dec, &STEREO_STAGE3_PDF) as i32;
        let i2 = dec_pdf(&mut dec, &STEREO_STAGE2_PDF);
        let i3 = dec_pdf(&mut dec, &STEREO_STAGE3_PDF) as i32;
        let wi0 = i0 + 3 * (n / 5);
        let wi1 = i2 + 3 * (n % 5);
        let w = STEREO_WEIGHTS_Q13;
        let w1 = w[wi1] + (((w[wi1 + 1] - w[wi1]) * 6554) >> 16) * (2 * i3 + 1);
        let w0 = w[wi0] + (((w[wi0 + 1] - w[wi0]) * 6554) >> 16) * (2 * i1 + 1) - w1;
        stereo_weights_q13 = Some((w0, w1));
        let side_coded = if lbrr_first {
            channels > 1 && lbrr_flags[1] & 1 != 0
        } else {
            channels > 1 && vad[1][0]
        };
        if !side_coded {
            mid_only = Some(dec_pdf(&mut dec, &MID_ONLY_PDF) == 1);
        }
    }

    // Frame type (§4.2.7.3). LBRR frames are always active.
    let frame_type = dec_pdf(&mut dec, &FRAME_TYPE_PDF[usize::from(active)]);
    let signal_type = match frame_type / 2 {
        0 => SilkSignalType::Inactive,
        1 => SilkSignalType::Unvoiced,
        _ => SilkSignalType::Voiced,
    };
    let quant_offset_high = frame_type % 2 == 1;

    // Subframe gains (§4.2.7.4). This is the first frame of
    // its type for the channel, so subframe 0 is coded
    // independently; the rest are delta-coded. The
    // previous-frame clamp on the independent gain needs
    // cross-packet state this stage does not keep, so the
    // raw index is reported (the clamp only raises gains
    // more than 16 steps below the previous frame's).
    let mut log_gains = Vec::with_capacity(cfg.subframes);
    for sub in 0..cfg.subframes {
        let log_gain = if sub == 0 {
            let msb = dec_pdf(&mut dec, &GAIN_MSB_PDF[frame_type / 2]);
            let lsb = dec_pdf(&mut dec, &[32; 8]);
            (msb * 8 + lsb) as i32
        } else {
            let delta = dec_pdf(&mut dec, &DELTA_GAIN_PDF) as i32;
            let prev = *log_gains.last().unwrap() as i32;
            (2 * delta - 16).max(prev + delta - 4).clamp(0, 63)
        };
        log_gains.push(log_gain as u8);
    }
    let gains_q16 = log_gains.iter().map(|g| gain_q16(*g)).collect();

    // LSF stage-1 index (§4.2.7.5.1). Stage-2 residuals
    // follow; decoding stops here.
    let wideband = usize::from(cfg.lpc_order == 16);
    let voiced = usize::from(signal_type == SilkSignalType::Voiced);
    let lsf_stage1 = dec_pdf(&mut dec, &LSF_STAGE1_PDF[wideband][voiced]);

    SilkFrame {
        config: cfg,
        stereo,
        vad,
        lbrr_present,
        lbrr_flags,
        first_frame: SilkFirstFrame {
            lbrr: lbrr_first,
            side_channel,
            stereo_weights_q13,
            mid_only,
            signal_type,
            quant_offset_high,
            log_gains,
            gains_q16,
            lsf_stage1,
        },
        bits_consumed: dec.tell(),
        frame_bits: frame.len() * 8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ogg::demux_ogg;
    use crate::opus::parse_opus_packet;

    fn fixture_frames(data: &[u8]) -> Vec<SilkFrame> {
        let demux = demux_ogg(data).unwrap();
        demux.packets[2..]
            .iter()
            .map(|packet| {
                let parsed = parse_opus_packet(&packet.data).unwrap();
                assert_eq!(parsed.frames.len(), 1);
                let range = parsed.frames[0].clone();
                parse_silk_frame(parsed.config, parsed.stereo, &packet.data[range]).unwrap()
            })
            .collect()
    }

    #[test]
    fn config_derivation() {
        let nb60 = silk_config(3).unwrap();
        assert_eq!(
            (
                nb60.bandwidth,
                nb60.internal_rate,
                nb60.silk_frame_ms,
                nb60.frames_per_packet,
                nb60.subframes,
                nb60.lpc_order
            ),
            ("NB", 8_000, 20, 3, 4, 10)
        );
        let mb40 = silk_config(6).unwrap();
        assert_eq!(
            (mb40.bandwidth, mb40.internal_rate, mb40.frames_per_packet),
            ("MB", 12_000, 2)
        );
        let hyb = silk_config(13).unwrap();
        assert_eq!(
            (hyb.mode, hyb.bandwidth, hyb.internal_rate, hyb.lpc_order),
            (OpusMode::Hybrid, "SWB", 16_000, 16)
        );
        assert_eq!(silk_config(12).unwrap().subframes, 2);
        assert!(silk_config(16).is_none());
        assert!(silk_config(31).is_none());
    }

    #[test]
    fn pdfs_sum_to_256() {
        for pdf in LBRR_FLAGS_PDF {
            assert_eq!(pdf.iter().sum::<u16>(), 256);
        }
        assert_eq!(STEREO_STAGE1_PDF.iter().sum::<u16>(), 256);
        assert_eq!(DELTA_GAIN_PDF.iter().sum::<u16>(), 256);
        for row in LSF_STAGE1_PDF.iter().flatten() {
            assert_eq!(row.iter().sum::<u16>(), 256);
        }
        for row in GAIN_MSB_PDF {
            assert_eq!(row.iter().sum::<u16>(), 256);
        }
    }

    /// Fixtures: 1.2 s synthetic speech-like signal (voiced
    /// bursts, pauses, fricative noise; formula in the
    /// commit message) encoded with FFmpeg 8.1.2 libopus,
    /// `-application voip -fec 1 -packet_loss 10`:
    /// NB `-ac 1 -b:a 8k -cutoff 4000`, NB60 same with
    /// `-frame_duration 60`, WB stereo `-ac 2 -b:a 24k
    /// -cutoff 8000`, Hybrid SWB `-ac 2 -b:a 32k -cutoff
    /// 12000` (encoder drops to SILK WB after 9 packets).
    #[test]
    fn nb_fixture_header_and_indices() {
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-silk-nb.opus"));
        assert_eq!(frames.len(), 61);
        assert!(frames
            .iter()
            .all(|f| f.config.bandwidth == "NB" && !f.stereo));
        // Loud bursts: most frames VAD-active, voiced or
        // unvoiced; inactive only where VAD is unset.
        let active = frames.iter().filter(|f| f.vad[0][0]).count();
        assert!(active >= 45, "active {active}");
        for f in &frames {
            assert_eq!(
                f.first_frame.signal_type == SilkSignalType::Inactive,
                !f.vad[0][0] && !f.first_frame.lbrr
            );
            assert_eq!(f.first_frame.log_gains.len(), 4);
            assert!(f.first_frame.lsf_stage1 < 32);
            assert!(f.bits_consumed > 0 && (f.bits_consumed as usize) < f.frame_bits);
            assert!(f.first_frame.stereo_weights_q13.is_none());
        }
        let voiced = frames
            .iter()
            .filter(|f| f.first_frame.signal_type == SilkSignalType::Voiced)
            .count();
        assert!(voiced >= 20, "voiced {voiced}");
    }

    #[test]
    fn nb60_fixture_three_frames_per_packet() {
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-silk-nb60.opus"));
        assert_eq!(frames.len(), 21);
        for f in &frames {
            assert_eq!(f.config.frames_per_packet, 3);
            assert_eq!(f.vad[0].len(), 3);
            // Per-frame LBRR mask is 0 or a non-zero 3-bit
            // value; symbol 0 has probability 0 (Table 4).
            assert!(f.lbrr_flags[0] < 8);
            assert_eq!(f.lbrr_present[0], f.lbrr_flags[0] != 0);
        }
    }

    #[test]
    fn wb_stereo_fixture_weights_mid_only_lbrr() {
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-silk-wb-stereo.opus"));
        assert_eq!(frames.len(), 61);
        // FEC was on: LBRR present in most packets.
        let lbrr = frames.iter().filter(|f| f.lbrr_present[0]).count();
        assert!(lbrr >= 40, "lbrr {lbrr}");
        for f in &frames {
            assert!(f.stereo && f.config.lpc_order == 16);
            let (w0, w1) = f.first_frame.stereo_weights_q13.unwrap();
            assert!(w0.abs() <= 20_000 && w1.abs() <= 20_000, "{w0} {w1}");
            assert!((f.bits_consumed as usize) < f.frame_bits);
        }
        // Right channel is 0.8x left, so the side channel is
        // usually inactive and mid-only usually signalled.
        let mid_only = frames
            .iter()
            .filter(|f| f.first_frame.mid_only == Some(true))
            .count();
        assert!(mid_only >= 30, "mid_only {mid_only}");
    }

    #[test]
    fn hybrid_fixture_silk_prefix_parses() {
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-hybrid-swb.opus"));
        assert_eq!(frames.len(), 61);
        let hybrid = frames
            .iter()
            .filter(|f| f.config.mode == OpusMode::Hybrid)
            .count();
        assert_eq!(hybrid, 9);
        assert!(frames[..9].iter().all(|f| f.config.bandwidth == "SWB"));
        assert!(frames[9..].iter().all(|f| f.config.bandwidth == "WB"));
        for f in &frames {
            assert!((f.bits_consumed as usize) < f.frame_bits);
        }
    }

    #[test]
    fn existing_hybrid_silk_fixture_parses() {
        // The pre-existing 32 kbit/s fixture: 9 Hybrid FB
        // packets then 4 SILK WB packets (see opus.rs).
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-opus.opus"));
        assert_eq!(frames.len(), 13);
        assert!(frames[..9]
            .iter()
            .all(|f| f.config.mode == OpusMode::Hybrid && f.config.bandwidth == "FB"));
        assert!(frames[9..]
            .iter()
            .all(|f| f.config.mode == OpusMode::Silk && f.config.bandwidth == "WB"));
        for f in &frames {
            assert!((f.bits_consumed as usize) < f.frame_bits);
        }
    }

    #[test]
    fn header_bits_match_msb_extraction() {
        // RFC §4.2.3: uniform header bits are the MSBs of the
        // first payload byte. Mono 20 ms: VAD then LBRR.
        let demux = demux_ogg(include_bytes!("../tests/fixtures/tone-silk-nb.opus")).unwrap();
        for packet in &demux.packets[2..] {
            let parsed = parse_silk_frame(1, false, &packet.data[1..]).unwrap();
            assert_eq!(parsed.vad[0][0], packet.data[1] & 0x80 != 0);
            assert_eq!(parsed.lbrr_present[0], packet.data[1] & 0x40 != 0);
        }
    }

    #[test]
    fn gain_dequant_bounds() {
        assert_eq!(gain_q16(0), 81920);
        assert!(gain_q16(63) > gain_q16(32) && gain_q16(32) > gain_q16(0));
        assert!(gain_q16(63) <= 1_686_110_208);
    }

    #[test]
    fn corrupt_input_never_panics() {
        assert!(parse_silk_frame(1, false, &[]).is_err());
        assert!(parse_silk_frame(31, true, &[1, 2, 3]).is_err());
        let demux =
            demux_ogg(include_bytes!("../tests/fixtures/tone-silk-wb-stereo.opus")).unwrap();
        let packet = &demux.packets[10].data;
        for cut in 1..packet.len() {
            let _ = parse_silk_frame(9, true, &packet[1..cut]);
        }
        for i in 1..packet.len() {
            for flip in [0x01u8, 0x80, 0xff] {
                let mut mutated = packet.clone();
                mutated[i] ^= flip;
                let parsed = parse_silk_frame(9, true, &mutated[1..]).unwrap();
                assert!(parsed.first_frame.lsf_stage1 < 32);
                assert!(parsed.first_frame.log_gains.iter().all(|g| *g < 64));
            }
        }
    }
}
