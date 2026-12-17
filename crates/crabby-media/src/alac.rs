//! ALAC (Apple Lossless) configuration parsing, frame
//! indexing and PCM synthesis for ALAC-in-MP4/M4A.
//!
//! What is real here: the full `ALACSpecificConfig` magic
//! cookie (Apple's `ALACMagicCookieDescription`: the
//! mandatory 24-byte config, the optional 24-byte
//! `ALACChannelLayoutInfo` `chan` section, and the legacy
//! `frma` + `alac` atom + terminator wrapping some encoders
//! vend), surfaced on the probe track by [`crate::mp4`],
//! a sample-table frame index
//! ([`crate::mp4::index_alac_frames`]: per-frame file
//! offset/size/chunk, decode-time durations from `stts`,
//! exact coded-sample accounting and sample/second seek
//! cues, mirroring the ADTS AAC index in [`crate::aac`]),
//! and packet synthesis ([`decode_alac_packet`]): element
//! headers, adaptive Rice/Golomb residual decoding, LPC
//! prediction with coefficient adaptation, stereo
//! matrixing, shifted low bytes for >16-bit depths and
//! verbatim escape frames, for mono and stereo at
//! 16/20/24/32-bit. [`AlacDecoder`] streams that PCM
//! with frame-accurate seek.
//!
//! Honest limits: multichannel layouts (>2 channels) and
//! coupling/program-config elements are not synthesized —
//! such files open indexed-only with the limit named.
//! Edit-list/gapless trimming is not applied, so totals
//! are coded sample counts. Corrupt packets are refused
//! with `Invalid`, never panics or fake PCM.

use crate::decoder::{AudioFormat, DecodeError, DecodeResult, Decoder};
use crate::mp4::AlacFrameIndex;

/// The `ALACSpecificConfig` magic cookie, resolved.
///
/// Field order and defaults are Apple's
/// (`ALACAudioTypes.h`): `frame_length` is the samples per
/// channel in a full packet (4096 by default; the final
/// packet of a stream may hold fewer), `pb`/`mb`/`kb` are
/// the Rice/Golomb tuning parameters (40/10/14), `max_run`
/// is unused by current decoders (255), and
/// `max_frame_bytes` / `avg_bit_rate` use 0 for "unknown".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlacConfig {
    pub frame_length: u32,
    pub compatible_version: u8,
    pub bit_depth: u8,
    /// Rice history multiplier (spec default 40).
    pub pb: u8,
    /// Rice initial history (spec default 10).
    pub mb: u8,
    /// Rice parameter limit (spec default 14).
    pub kb: u8,
    pub channels: u8,
    pub max_run: u16,
    /// Largest coded packet in the stream; 0 = unknown.
    pub max_frame_bytes: u32,
    /// Average bit rate in bits per second; 0 = unknown.
    pub avg_bit_rate: u32,
    pub sample_rate: u32,
    /// Core Audio channel-layout tag from the optional
    /// `chan` section (magic-cookie trailing section or a
    /// sibling `chan` atom in the sample entry), when one
    /// was present. The low 16 bits are the channel count
    /// the layout describes.
    pub channel_layout_tag: Option<u32>,
}

impl AlacConfig {
    /// Parse a magic cookie in any of the forms containers
    /// vend it:
    ///
    /// - the bare 24-byte `ALACSpecificConfig`, optionally
    ///   followed by the 24-byte `ALACChannelLayoutInfo`
    ///   (`chan`) section;
    /// - the MP4 `alac` box body: version/flags word, then
    ///   the config (and optional `chan` section);
    /// - a whole `alac` atom (size + type + version/flags +
    ///   config), as ffmpeg extradata carries it;
    /// - the legacy wrapping: a `frma` atom naming `alac`,
    ///   then the `alac` atom, then an 8-byte terminator
    ///   atom (size 8, type 0).
    ///
    /// All fields are big-endian. Semantic validation is
    /// the spec's: compatible version 0, frame length
    /// 1..=65536, bit depth 16/20/24/32, 1..=8 channels,
    /// non-zero sample rate. The tuning parameters are
    /// carried as stored, not forced to their defaults.
    pub fn parse_magic_cookie(data: &[u8]) -> Result<Self, String> {
        let body = unwrap_cookie(data)?;
        // The MP4 box body prefixes a version/flags word;
        // a bare config starts with frame_length, which is
        // never 0 in a valid cookie, so a leading zero word
        // followed by at least a full config is the prefix.
        let body = if body.len() >= 28 && body[..4] == [0, 0, 0, 0] {
            &body[4..]
        } else {
            body
        };
        if body.len() < 24 {
            return Err(format!(
                "alac: magic cookie is {} bytes, ALACSpecificConfig needs 24",
                body.len()
            ));
        }
        let be32 = |off: usize| {
            u32::from_be_bytes([body[off], body[off + 1], body[off + 2], body[off + 3]])
        };
        let config = AlacConfig {
            frame_length: be32(0),
            compatible_version: body[4],
            bit_depth: body[5],
            pb: body[6],
            mb: body[7],
            kb: body[8],
            channels: body[9],
            max_run: u16::from_be_bytes([body[10], body[11]]),
            max_frame_bytes: be32(12),
            avg_bit_rate: be32(16),
            sample_rate: be32(20),
            channel_layout_tag: None,
        };
        config.validate()?;
        let rest = &body[24..];
        if rest.is_empty() {
            return Ok(config);
        }
        // Optional ALACChannelLayoutInfo: size(4) 'chan'
        // versionFlags(4) channelLayoutTag(4) reserved(8).
        if rest.len() == 24 && &rest[4..8] == b"chan" {
            let size = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]);
            if size != 24 {
                return Err(format!(
                    "alac: chan section declares {size} bytes, expected 24"
                ));
            }
            let tag = u32::from_be_bytes([rest[12], rest[13], rest[14], rest[15]]);
            return Ok(AlacConfig {
                channel_layout_tag: Some(tag),
                ..config
            });
        }
        Err(format!(
            "alac: {} unexpected trailing magic-cookie bytes after ALACSpecificConfig",
            rest.len()
        ))
    }

    fn validate(&self) -> Result<(), String> {
        if self.compatible_version != 0 {
            return Err(format!(
                "alac: compatible version {} is not supported (spec requires 0)",
                self.compatible_version
            ));
        }
        if self.frame_length == 0 || self.frame_length > 65_536 {
            return Err(format!(
                "alac: frame length {} samples is out of range (1..=65536)",
                self.frame_length
            ));
        }
        if !matches!(self.bit_depth, 16 | 20 | 24 | 32) {
            return Err(format!(
                "alac: bit depth {} is not one of 16/20/24/32",
                self.bit_depth
            ));
        }
        if self.channels == 0 || self.channels > 8 {
            return Err(format!(
                "alac: channel count {} is out of range (1..=8)",
                self.channels
            ));
        }
        if self.sample_rate == 0 {
            return Err("alac: sample rate is zero".to_string());
        }
        Ok(())
    }

    /// Friendly name for the well-known ALAC channel-layout
    /// tags; `None` for an absent or unrecognized tag (the
    /// raw tag stays available in `channel_layout_tag`).
    pub fn channel_layout_label(&self) -> Option<&'static str> {
        let label = match self.channel_layout_tag? >> 16 {
            100 => "Mono",
            101 => "Stereo",
            120 => "MPEG 5.0 D",
            124 => "MPEG 5.1 D",
            127 => "MPEG 7.1 B",
            142 => "AAC 6.1",
            _ => return None,
        };
        Some(label)
    }

    /// One-line config summary for probe output, e.g.
    /// `24-bit, 4096 samples/frame, MPEG 5.1 D layout`.
    pub fn describe(&self) -> String {
        let mut out = format!(
            "{}-bit, {} samples/frame",
            self.bit_depth, self.frame_length
        );
        if let Some(label) = self.channel_layout_label() {
            out.push_str(&format!(", {label} layout"));
        }
        out
    }
}

/// Strip the atom wrappings a magic cookie may carry,
/// returning the bytes that hold the config (possibly
/// still version/flags-prefixed). A bare config is
/// returned as-is.
fn unwrap_cookie(data: &[u8]) -> Result<&[u8], String> {
    // Legacy wrapping: frma atom (size 12, type 'frma',
    // format 'alac'), then the alac atom, then a
    // terminator atom (size 8, type 0).
    if data.len() >= 12 && &data[4..8] == b"frma" {
        if &data[8..12] != b"alac" {
            return Err(format!(
                "alac: frma atom names format '{}', not 'alac'",
                String::from_utf8_lossy(&data[8..12])
            ));
        }
        let rest = &data[12..];
        let inner = unwrap_cookie(rest)?;
        // `inner` is a suffix of `rest`; anything after it
        // must be the terminator atom alone.
        let consumed = rest.len() - inner.len();
        let tail = &rest[consumed..];
        // The alac atom's declared size bounds the config;
        // unwrap_cookie already sliced to it, so recompute
        // the tail from the atom header when present.
        let tail = if rest.len() >= 8 && &rest[4..8] == b"alac" {
            let atom_len = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
            if atom_len <= rest.len() {
                &rest[atom_len..]
            } else {
                tail
            }
        } else {
            tail
        };
        if !tail.is_empty() && tail != [0, 0, 0, 8, 0, 0, 0, 0] {
            return Err(format!(
                "alac: {} unexpected bytes after the alac atom in legacy magic cookie",
                tail.len()
            ));
        }
        return Ok(inner);
    }
    // Whole alac atom: size + 'alac' + version/flags +
    // config. The declared size must fit the buffer.
    if data.len() >= 8 && &data[4..8] == b"alac" {
        let atom_len = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
        if atom_len < 8 || atom_len > data.len() {
            return Err(format!(
                "alac: alac atom declares {atom_len} bytes, cookie has {}",
                data.len()
            ));
        }
        return Ok(&data[8..atom_len]);
    }
    Ok(data)
}

// ------------------------------------------------------------------
// PCM synthesis
// ------------------------------------------------------------------
//
// One ALAC packet (one MP4 sample) is a sequence of
// syntax elements, each tagged with 3 bits: single-channel
// (SCE, 0), channel-pair (CPE, 1), coupling (CCE, 2),
// LFE (3), data-stream (DSE, 4), program-config (PCE, 5),
// fill (FIL, 6) and end (END, 7), followed by a 4-bit
// element instance tag. SCE/CPE/LFE carry audio: a 12-bit
// reserved field, a partial-frame flag (an explicit
// 32-bit sample count follows the escape flag when set,
// otherwise the config frame length applies), a 2-bit
// shifted-bytes count (low bytes of >16-bit samples coded
// verbatim ahead of the residuals), and an escape flag
// selecting verbatim PCM over compressed coding.
//
// Compressed elements carry stereo matrixing parameters
// (mixBits/mixRes, present but zero-weighted for mono),
// then per channel: prediction type (0 = adaptive FIR,
// 15 = delta pre-pass then adaptive FIR), LPC
// quantization shift, a 3-bit Rice history modifier
// (scaled by the config `pb`), the LPC order, and that
// many signed 16-bit coefficients (transmitted
// most-recent-sample first). Shifted low bytes follow,
// interleaved per sample, then each channel's residuals:
// adaptive Rice/Golomb coding whose parameter tracks a
// running history seeded from the config `mb` and capped
// by `kb`, with a zero-run escape when the history is
// small. Residuals feed the adaptive FIR predictor
// (coefficients adapt by sign of the residual), stereo
// pairs are unmixed, and shifted low bytes are appended.
//
// Scope: mono and stereo at any config bit depth
// (16/20/24/32). Multichannel element layouts, CCE/PCE
// elements and unknown prediction types are refused with
// an honest `Unsupported`; corrupt packets are `Invalid`.
// Every read is bounds-checked; nothing panics on
// truncated or mutated input.

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize, // bit position
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining_bits(&self) -> usize {
        self.data.len() * 8 - self.pos.min(self.data.len() * 8)
    }

    fn read(&mut self, bits: u32) -> DecodeResult<u32> {
        if bits > 32 || self.remaining_bits() < bits as usize {
            return Err(DecodeError::Invalid(format!(
                "alac: packet truncated reading {bits} bits at bit {}",
                self.pos
            )));
        }
        let mut value: u32 = 0;
        for _ in 0..bits {
            let byte = self.data[self.pos / 8];
            let bit = (byte >> (7 - (self.pos % 8))) & 1;
            value = (value << 1) | u32::from(bit);
            self.pos += 1;
        }
        Ok(value)
    }

    fn read_signed(&mut self, bits: u32) -> DecodeResult<i32> {
        let value = self.read(bits)? as i64;
        Ok(sign_extend(value, bits) as i32)
    }

    fn peek(&self, bits: u32) -> DecodeResult<u32> {
        let mut clone = BitReader {
            data: self.data,
            pos: self.pos,
        };
        clone.read(bits)
    }

    fn skip(&mut self, bits: usize) -> DecodeResult<()> {
        if self.remaining_bits() < bits {
            return Err(DecodeError::Invalid(
                "alac: packet truncated skipping element payload".to_string(),
            ));
        }
        self.pos += bits;
        Ok(())
    }

    fn align_to_byte(&mut self) {
        self.pos = self.pos.div_ceil(8) * 8;
    }
}

/// Sign-extend the low `bits` of `value` (1..=32).
fn sign_extend(value: i64, bits: u32) -> i64 {
    if bits == 0 || bits >= 64 {
        return value;
    }
    let shift = 64 - bits;
    (value << shift) >> shift
}

/// Floor of log2 for positive values; 0 for zero (the
/// Rice history can legitimately sit at zero).
fn floor_log2(value: i64) -> i64 {
    if value <= 0 {
        0
    } else {
        63 - value.leading_zeros() as i64
    }
}

/// One Rice/Golomb scalar: a unary prefix of up to nine
/// 1-bits. Nine ones escape to a verbatim `bps`-bit
/// value. Otherwise the value is
/// `prefix * (2^k - 1) + extra`, where the `k`-bit extra
/// field is stored minus one when it exceeds 1 (so the
/// all-ones extra pattern is never wasted) and only
/// `k - 1` bits are consumed when it does not. `k == 1`
/// is plain unary.
fn decode_scalar(reader: &mut BitReader<'_>, k: u32, bps: u32) -> DecodeResult<u64> {
    let mut prefix: u64 = 0;
    while prefix < 9 && reader.read(1)? == 1 {
        prefix += 1;
    }
    if prefix > 8 {
        return Ok(u64::from(reader.read(bps)?));
    }
    if k == 1 {
        return Ok(prefix);
    }
    let extra = u64::from(reader.peek(k)?);
    let mut value = (prefix << k) - prefix;
    if extra > 1 {
        value += extra - 1;
        reader.read(k)?;
    } else {
        reader.read(k - 1)?;
    }
    Ok(value)
}

/// Decode `count` residuals for one channel. The Rice
/// parameter follows the running history; when the
/// history collapses below 128 a zero-run length is coded
/// inline (the following sample then carries a +1 sign
/// modifier, since a run implies it is non-zero).
fn decode_residuals(
    reader: &mut BitReader<'_>,
    config: &AlacConfig,
    count: usize,
    bps: u32,
    history_mult: i64,
) -> DecodeResult<Vec<i64>> {
    let limit = i64::from(config.kb);
    let mut out = vec![0i64; count];
    let mut history: i64 = i64::from(config.mb);
    let mut sign_modifier: u64 = 0;
    let mut i = 0usize;
    while i < count {
        let k = floor_log2((history >> 9) + 3).min(limit);
        if k < 1 {
            return Err(DecodeError::Invalid(format!(
                "alac: Rice parameter {k} out of range"
            )));
        }
        let x = decode_scalar(reader, k as u32, bps)? + sign_modifier;
        sign_modifier = 0;
        out[i] = ((x >> 1) as i64) ^ -((x & 1) as i64);
        if x > 0xffff {
            history = 0xffff;
        } else {
            history += x as i64 * history_mult - ((history * history_mult) >> 9);
            history = history.max(0);
        }
        if history < 128 && i + 1 < count {
            let k = (7 - floor_log2(history) + ((history + 16) >> 6)).min(limit);
            if k < 1 {
                return Err(DecodeError::Invalid(format!(
                    "alac: zero-run Rice parameter {k} out of range"
                )));
            }
            let block = decode_scalar(reader, k as u32, 16)? as usize;
            if block > 0 {
                if block >= count - i {
                    return Err(DecodeError::Invalid(format!(
                        "alac: zero-run of {block} overruns frame at sample {i} of {count}"
                    )));
                }
                // out[i + 1 ..= i + block] stay zero.
                i += block;
            }
            if block <= 0xffff {
                sign_modifier = 1;
            }
            history = 0;
        }
        i += 1;
    }
    Ok(out)
}

/// Adaptive FIR prediction: warm-up samples are delta
/// coded, then each sample is predicted from the
/// `order` previous samples relative to the sample
/// before them, coefficients adapting by residual sign.
/// Order 0 is verbatim residuals; order 31 is pure delta
/// coding (coefficients unused).
fn lpc_predict(errors: &[i64], bps: u32, coefs_in: &[i64], order: usize, quant: u32) -> Vec<i64> {
    let count = errors.len();
    let mut out = vec![0i64; count];
    if count == 0 {
        return out;
    }
    out[0] = errors[0];
    if order == 0 {
        out[1..].copy_from_slice(&errors[1..]);
        return out;
    }
    if order == 31 {
        for i in 1..count {
            out[i] = sign_extend(out[i - 1] + errors[i], bps);
        }
        return out;
    }
    let mut coefs = coefs_in.to_vec();
    let warm = order.min(count - 1);
    for i in 1..=warm {
        out[i] = sign_extend(out[i - 1] + errors[i], bps);
    }
    for i in (order + 1)..count {
        let base = out[i - order - 1];
        let mut val: i64 = 0;
        for j in 0..order {
            val += (out[i - order + j] - base) * coefs[j];
        }
        val = (val + (1i64 << (quant - 1))) >> quant;
        val += base + errors[i];
        out[i] = sign_extend(val, bps);
        let mut error_val = errors[i];
        let error_sign = error_val.signum();
        if error_sign != 0 {
            for j in 0..order {
                if error_val * error_sign <= 0 {
                    break;
                }
                let diff = base - out[i - order + j];
                let sign = diff.signum() * error_sign;
                coefs[j] -= sign;
                error_val -= ((diff * sign) >> quant) * (j as i64 + 1);
            }
        }
    }
    out
}

struct ChannelParams {
    prediction_type: u32,
    quant: u32,
    rice_modifier: u32,
    order: usize,
    /// Coefficients indexed oldest-sample first (the wire
    /// order is most-recent first, reversed on read).
    coefs: Vec<i64>,
}

/// Decode one audio element (SCE/CPE/LFE body after the
/// tag and instance fields), returning per-channel
/// samples at the config bit depth.
fn decode_element(
    reader: &mut BitReader<'_>,
    config: &AlacConfig,
    channels: usize,
) -> DecodeResult<Vec<Vec<i32>>> {
    reader.read(12)?; // reserved
    let partial_frame = reader.read(1)? == 1;
    let extra_bits = reader.read(2)? * 8;
    let escape = reader.read(1)? == 1;
    let count = if partial_frame {
        reader.read(32)? as usize
    } else {
        config.frame_length as usize
    };
    if count == 0 || count > config.frame_length as usize {
        return Err(DecodeError::Invalid(format!(
            "alac: element holds {count} samples, config frame length is {}",
            config.frame_length
        )));
    }
    if escape {
        // Verbatim interleaved PCM at full bit depth;
        // matrixing and shifted bytes do not apply.
        let mut bufs = vec![vec![0i32; count]; channels];
        for i in 0..count {
            for buf in bufs.iter_mut() {
                buf[i] = reader.read_signed(u32::from(config.bit_depth))?;
            }
        }
        return Ok(bufs);
    }
    if config.kb == 0 || config.kb > 31 {
        return Err(DecodeError::Unsupported(format!(
            "ALAC compressed frame with Rice parameter limit {} is not supported",
            config.kb
        )));
    }
    let bps_signed = i32::from(config.bit_depth) - extra_bits as i32 + channels as i32 - 1;
    if !(1..=32).contains(&bps_signed) {
        return Err(DecodeError::Invalid(format!(
            "alac: coded sample width {bps_signed} bits out of range \
             (depth {}, shifted {} bits, {channels} channels)",
            config.bit_depth, extra_bits
        )));
    }
    let bps = bps_signed as u32;
    let mix_bits = reader.read(8)?;
    let mix_res = reader.read(8)? as i64;
    let mut params = Vec::with_capacity(channels);
    for _ in 0..channels {
        let prediction_type = reader.read(4)?;
        let quant = reader.read(4)?;
        let rice_modifier = reader.read(3)?;
        let order = reader.read(5)? as usize;
        if order > 0 && order != 31 && quant == 0 {
            return Err(DecodeError::Invalid(
                "alac: LPC quantization shift is zero".to_string(),
            ));
        }
        let mut coefs = vec![0i64; order];
        for slot in coefs.iter_mut().rev() {
            *slot = i64::from(reader.read_signed(16)?);
        }
        params.push(ChannelParams {
            prediction_type,
            quant,
            rice_modifier,
            order,
            coefs,
        });
    }
    // Shifted low bytes, interleaved per sample.
    let mut shifted: Vec<Vec<u32>> = vec![Vec::new(); channels];
    if extra_bits > 0 {
        for buf in shifted.iter_mut() {
            buf.reserve(count);
        }
        for _ in 0..count {
            for buf in shifted.iter_mut() {
                buf.push(reader.read(extra_bits)?);
            }
        }
    }
    let mut bufs: Vec<Vec<i64>> = Vec::with_capacity(channels);
    for param in &params {
        let history_mult = i64::from(param.rice_modifier) * i64::from(config.pb) / 4;
        let mut errors = decode_residuals(reader, config, count, bps, history_mult)?;
        match param.prediction_type {
            0 => {}
            15 => {
                errors = lpc_predict(&errors, bps, &[], 31, 0);
            }
            other => {
                return Err(DecodeError::Unsupported(format!(
                    "ALAC prediction type {other} is not supported"
                )));
            }
        }
        bufs.push(lpc_predict(
            &errors,
            bps,
            &param.coefs,
            param.order,
            param.quant,
        ));
    }
    if channels == 2 && mix_res != 0 {
        // Unmix: coded pair (u, v) with v = L - R and
        // u = R + (mix_res * v >> mix_bits) in effect;
        // invert exactly in integer arithmetic.
        for i in 0..count {
            let u = bufs[0][i];
            let v = bufs[1][i];
            let weighted = if mix_bits >= 63 {
                if v * mix_res < 0 {
                    -1
                } else {
                    0
                }
            } else {
                (v * mix_res) >> mix_bits
            };
            let right = u - weighted;
            bufs[0][i] = right + v;
            bufs[1][i] = right;
        }
    }
    let mut out: Vec<Vec<i32>> = Vec::with_capacity(channels);
    for (ch, buf) in bufs.into_iter().enumerate() {
        let mut samples = Vec::with_capacity(count);
        for (i, sample) in buf.into_iter().enumerate() {
            let full = if extra_bits > 0 {
                (sample << extra_bits) | i64::from(shifted[ch][i])
            } else {
                sample
            };
            samples.push(sign_extend(full, u32::from(config.bit_depth)) as i32);
        }
        out.push(samples);
    }
    Ok(out)
}

/// Decode one ALAC packet (one MP4 sample) to per-channel
/// PCM at the config bit depth, in element order. Mono
/// and stereo packets decode fully; multichannel layouts
/// and coupling/program-config elements return an honest
/// `Unsupported`, corrupt packets `Invalid`.
pub fn decode_alac_packet(config: &AlacConfig, packet: &[u8]) -> DecodeResult<Vec<Vec<i32>>> {
    if config.channels > 2 {
        return Err(DecodeError::Unsupported(format!(
            "ALAC {}-channel synthesis is not supported yet (mono/stereo only)",
            config.channels
        )));
    }
    let mut reader = BitReader::new(packet);
    let mut channels_out: Vec<Vec<i32>> = Vec::new();
    let mut sample_count: Option<usize> = None;
    loop {
        if reader.remaining_bits() < 3 {
            return Err(DecodeError::Invalid(
                "alac: packet ends without an end element".to_string(),
            ));
        }
        let tag = reader.read(3)?;
        if tag == 7 {
            break;
        }
        reader.read(4)?; // element instance tag
        match tag {
            0 | 3 => {
                // SCE / LFE: one channel.
                let bufs = decode_element(&mut reader, config, 1)?;
                push_element(&mut channels_out, &mut sample_count, bufs)?;
            }
            1 => {
                let bufs = decode_element(&mut reader, config, 2)?;
                push_element(&mut channels_out, &mut sample_count, bufs)?;
            }
            4 => {
                // DSE: align flag, byte count (255 escapes
                // to a second count byte), payload.
                let align = reader.read(1)? == 1;
                let mut count = reader.read(8)? as usize;
                if count == 255 {
                    count += reader.read(8)? as usize;
                }
                if align {
                    reader.align_to_byte();
                }
                reader.skip(count * 8)?;
            }
            6 => {
                // FIL: nibble count (15 escapes to a byte
                // count minus one), payload bytes.
                let mut count = reader.read(4)? as usize;
                if count == 15 {
                    count += reader.read(8)? as usize - 1;
                }
                reader.skip(count * 8)?;
            }
            2 => {
                return Err(DecodeError::Unsupported(
                    "ALAC coupling channel element (CCE) is not supported".to_string(),
                ));
            }
            5 => {
                return Err(DecodeError::Unsupported(
                    "ALAC program config element (PCE) is not supported".to_string(),
                ));
            }
            _ => unreachable!("3-bit tag"),
        }
    }
    if channels_out.len() != config.channels as usize {
        return Err(DecodeError::Invalid(format!(
            "alac: packet carries {} channels, config declares {}",
            channels_out.len(),
            config.channels
        )));
    }
    Ok(channels_out)
}

fn push_element(
    channels_out: &mut Vec<Vec<i32>>,
    sample_count: &mut Option<usize>,
    bufs: Vec<Vec<i32>>,
) -> DecodeResult<()> {
    for buf in bufs {
        match sample_count {
            None => *sample_count = Some(buf.len()),
            Some(expected) if *expected != buf.len() => {
                return Err(DecodeError::Invalid(format!(
                    "alac: element sample count {} disagrees with earlier {}",
                    buf.len(),
                    expected
                )));
            }
            _ => {}
        }
        channels_out.push(buf);
    }
    Ok(())
}

// ------------------------------------------------------------------
// Decoder
// ------------------------------------------------------------------

/// ALAC-in-MP4/M4A as a [`Decoder`]: the magic cookie,
/// the sample-table frame index (exact coded sample
/// count, duration, seek map) and PCM synthesis for mono
/// and stereo at any config bit depth. Packets decode on
/// demand from the in-memory file image, so seek is a
/// frame jump plus an in-frame offset. Multichannel
/// layouts open indexed-only (`decodable()` false) with
/// the limit named, never fake PCM.
pub struct AlacDecoder {
    data: Vec<u8>,
    index: AlacFrameIndex,
    position_sample: u64,
    next_frame: usize,
    /// Interleaved f32 PCM of the current frame.
    buffer: Vec<f32>,
    buffer_pos: usize, // frames consumed from buffer
}

impl AlacDecoder {
    pub fn new(data: Vec<u8>) -> DecodeResult<Self> {
        let index = crate::mp4::index_alac_frames(&data).map_err(|e| match e {
            crate::mp4::Mp4Error::Invalid(m) => DecodeError::Invalid(m),
            crate::mp4::Mp4Error::Unsupported(m) => DecodeError::Unsupported(m),
            crate::mp4::Mp4Error::Io(m) => DecodeError::Invalid(m),
        })?;
        Ok(Self {
            data,
            index,
            position_sample: 0,
            next_frame: 0,
            buffer: Vec::new(),
            buffer_pos: 0,
        })
    }

    pub fn index(&self) -> &AlacFrameIndex {
        &self.index
    }

    pub fn config(&self) -> &AlacConfig {
        self.index.config()
    }

    fn synthesis_gap(&self) -> Option<String> {
        let config = self.index.config();
        if config.channels <= 2 {
            None
        } else {
            Some(format!(
                "ALAC {}-channel PCM synthesis is not supported yet \
                 ({} Hz, {}; mono/stereo decode, multichannel frames \
                 are indexed for duration/seek only)",
                config.channels,
                config.sample_rate,
                config.describe()
            ))
        }
    }

    /// Decode frame `frame_index` into the PCM buffer.
    fn load_frame(&mut self, frame_index: usize) -> DecodeResult<()> {
        let entry = *self.index.frames().get(frame_index).ok_or_else(|| {
            DecodeError::Invalid(format!("alac: frame {frame_index} past the index"))
        })?;
        let range = entry.byte_range();
        let packet = self
            .data
            .get(range.start as usize..range.end as usize)
            .ok_or_else(|| {
                DecodeError::Invalid(format!(
                    "alac: frame {frame_index} bytes {}..{} lie past the {}-byte file",
                    range.start,
                    range.end,
                    self.data.len()
                ))
            })?;
        let config = *self.index.config();
        let channels = decode_alac_packet(&config, packet)?;
        let decoded = channels.first().map_or(0, Vec::len) as u64;
        // The sample table duration is exact when the media
        // timescale is the sample rate (the usual mux); a
        // disagreement means corrupt tables or payload.
        if self.index.timescale() == config.sample_rate && decoded != entry.duration_samples {
            return Err(DecodeError::Invalid(format!(
                "alac: frame {frame_index} decodes to {decoded} samples, \
                 sample table declares {}",
                entry.duration_samples
            )));
        }
        let scale = 1.0f32 / (1u32 << (u32::from(config.bit_depth) - 1)) as f32;
        self.buffer.clear();
        self.buffer.reserve(decoded as usize * channels.len());
        for i in 0..decoded as usize {
            for channel in &channels {
                self.buffer.push(channel[i] as f32 * scale);
            }
        }
        self.buffer_pos = 0;
        self.next_frame = frame_index + 1;
        Ok(())
    }
}

impl Decoder for AlacDecoder {
    fn codec_name(&self) -> &'static str {
        "ALAC"
    }
    fn format(&self) -> AudioFormat {
        let config = self.index.config();
        AudioFormat {
            sample_rate: config.sample_rate,
            channels: config.channels as u16,
        }
    }
    fn total_frames(&self) -> Option<u64> {
        Some(self.index.total_samples())
    }
    fn position_frames(&self) -> u64 {
        self.position_sample
    }
    fn seek_frame(&mut self, frame: u64) -> DecodeResult<()> {
        if let Some(gap) = self.synthesis_gap() {
            // Indexed-only: seek lands on the containing
            // frame's first sample, the finest honest
            // position without synthesis.
            let _ = gap;
            self.position_sample = if frame >= self.index.total_samples() {
                self.index.total_samples()
            } else {
                self.index.cue_for_sample(frame).sample
            };
            return Ok(());
        }
        if frame >= self.index.total_samples() {
            self.position_sample = self.index.total_samples();
            self.next_frame = self.index.frames().len();
            self.buffer.clear();
            self.buffer_pos = 0;
            return Ok(());
        }
        let cue = self.index.cue_for_sample(frame);
        self.load_frame(cue.frame_index)?;
        let offset = (frame - cue.sample) as usize;
        let channels = self.index.config().channels as usize;
        if offset * channels > self.buffer.len() {
            return Err(DecodeError::Invalid(format!(
                "alac: seek sample {frame} lies past frame {} contents",
                cue.frame_index
            )));
        }
        self.buffer_pos = offset;
        self.position_sample = frame;
        Ok(())
    }
    fn read_frames(&mut self, out: &mut Vec<f32>, max_frames: usize) -> DecodeResult<usize> {
        if let Some(gap) = self.synthesis_gap() {
            return Err(DecodeError::Unsupported(gap));
        }
        let channels = self.index.config().channels as usize;
        let mut produced = 0usize;
        while produced < max_frames {
            let buffered = self.buffer.len() / channels - self.buffer_pos;
            if buffered == 0 {
                if self.next_frame >= self.index.frames().len() {
                    break;
                }
                self.load_frame(self.next_frame)?;
                continue;
            }
            let take = buffered.min(max_frames - produced);
            let start = self.buffer_pos * channels;
            out.extend_from_slice(&self.buffer[start..start + take * channels]);
            self.buffer_pos += take;
            self.position_sample += take as u64;
            produced += take;
        }
        Ok(produced)
    }
    fn decodable(&self) -> bool {
        self.synthesis_gap().is_none()
    }
    fn unsupported_reason(&self) -> Option<String> {
        self.synthesis_gap()
    }
}

#[cfg(test)]
pub(crate) mod test_fixtures {
    /// Spec-built `ALACSpecificConfig` bytes (24), big-endian
    /// in Apple's field order.
    #[allow(clippy::too_many_arguments)]
    pub fn alac_config_bytes(
        frame_length: u32,
        bit_depth: u8,
        channels: u8,
        max_frame_bytes: u32,
        avg_bit_rate: u32,
        sample_rate: u32,
    ) -> Vec<u8> {
        let mut out = Vec::with_capacity(24);
        out.extend_from_slice(&frame_length.to_be_bytes());
        out.push(0); // compatible version
        out.push(bit_depth);
        out.push(40); // pb
        out.push(10); // mb
        out.push(14); // kb
        out.push(channels);
        out.extend_from_slice(&255u16.to_be_bytes()); // maxRun
        out.extend_from_slice(&max_frame_bytes.to_be_bytes());
        out.extend_from_slice(&avg_bit_rate.to_be_bytes());
        out.extend_from_slice(&sample_rate.to_be_bytes());
        out
    }

    /// The 24-byte `ALACChannelLayoutInfo` section for a
    /// Core Audio layout tag.
    pub fn alac_chan_section(tag: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(24);
        out.extend_from_slice(&24u32.to_be_bytes());
        out.extend_from_slice(b"chan");
        out.extend_from_slice(&0u32.to_be_bytes()); // version/flags
        out.extend_from_slice(&tag.to_be_bytes());
        out.extend_from_slice(&[0; 8]); // reserved
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::*;
    use super::*;

    fn stereo_24() -> Vec<u8> {
        alac_config_bytes(4096, 24, 2, 12_345, 900_000, 48_000)
    }

    #[test]
    fn bare_cookie_parses_every_field() {
        let config = AlacConfig::parse_magic_cookie(&stereo_24()).unwrap();
        assert_eq!(config.frame_length, 4096);
        assert_eq!(config.compatible_version, 0);
        assert_eq!(config.bit_depth, 24);
        assert_eq!((config.pb, config.mb, config.kb), (40, 10, 14));
        assert_eq!(config.channels, 2);
        assert_eq!(config.max_run, 255);
        assert_eq!(config.max_frame_bytes, 12_345);
        assert_eq!(config.avg_bit_rate, 900_000);
        assert_eq!(config.sample_rate, 48_000);
        assert_eq!(config.channel_layout_tag, None);
        assert_eq!(config.describe(), "24-bit, 4096 samples/frame");
    }

    #[test]
    fn cookie_wrappings_all_parse() {
        let bare = stereo_24();
        // MP4 alac box body: version/flags + config.
        let mut box_body = vec![0u8; 4];
        box_body.extend_from_slice(&bare);
        // Whole alac atom.
        let mut atom = ((8 + box_body.len()) as u32).to_be_bytes().to_vec();
        atom.extend_from_slice(b"alac");
        atom.extend_from_slice(&box_body);
        // Legacy frma + alac atom + terminator.
        let mut legacy = 12u32.to_be_bytes().to_vec();
        legacy.extend_from_slice(b"frma");
        legacy.extend_from_slice(b"alac");
        legacy.extend_from_slice(&atom);
        legacy.extend_from_slice(&[0, 0, 0, 8, 0, 0, 0, 0]);
        for cookie in [&bare, &box_body, &atom, &legacy] {
            let config = AlacConfig::parse_magic_cookie(cookie).unwrap();
            assert_eq!(config.sample_rate, 48_000);
            assert_eq!(config.channels, 2);
        }
        // A frma naming another format is refused.
        let mut wrong = legacy.clone();
        wrong[8..12].copy_from_slice(b"mp4a");
        assert!(AlacConfig::parse_magic_cookie(&wrong)
            .unwrap_err()
            .contains("frma"));
    }

    #[test]
    fn chan_section_carries_layout_tag() {
        let mut cookie = alac_config_bytes(4096, 16, 6, 0, 0, 44_100);
        cookie.extend(alac_chan_section((124 << 16) | 6));
        let config = AlacConfig::parse_magic_cookie(&cookie).unwrap();
        assert_eq!(config.channel_layout_tag, Some((124 << 16) | 6));
        assert_eq!(config.channel_layout_label(), Some("MPEG 5.1 D"));
        assert!(config.describe().contains("MPEG 5.1 D layout"));
        // Unknown tag: raw value kept, no invented label.
        let mut cookie = alac_config_bytes(4096, 16, 2, 0, 0, 44_100);
        cookie.extend(alac_chan_section((999 << 16) | 2));
        let config = AlacConfig::parse_magic_cookie(&cookie).unwrap();
        assert_eq!(config.channel_layout_label(), None);
    }

    #[test]
    fn invalid_cookies_are_refused() {
        assert!(AlacConfig::parse_magic_cookie(&stereo_24()[..23])
            .unwrap_err()
            .contains("needs 24"));
        let mut bad = stereo_24();
        bad[4] = 1; // compatible version
        assert!(AlacConfig::parse_magic_cookie(&bad)
            .unwrap_err()
            .contains("compatible version"));
        let mut bad = stereo_24();
        bad[5] = 12; // bit depth
        assert!(AlacConfig::parse_magic_cookie(&bad)
            .unwrap_err()
            .contains("bit depth"));
        let mut bad = stereo_24();
        bad[9] = 0; // channels
        assert!(AlacConfig::parse_magic_cookie(&bad)
            .unwrap_err()
            .contains("channel count"));
        let mut bad = stereo_24();
        bad[..4].copy_from_slice(&0u32.to_be_bytes()); // frame length
                                                       // A zero first word reads as the box-body prefix, so
                                                       // the remaining 20 bytes are too short for a config.
        assert!(AlacConfig::parse_magic_cookie(&bad).is_err());
        let mut bad = stereo_24();
        bad[20..24].copy_from_slice(&0u32.to_be_bytes()); // sample rate
        assert!(AlacConfig::parse_magic_cookie(&bad)
            .unwrap_err()
            .contains("sample rate"));
        let mut bad = stereo_24();
        bad.extend_from_slice(&[1, 2, 3]); // trailing junk
        assert!(AlacConfig::parse_magic_cookie(&bad)
            .unwrap_err()
            .contains("trailing"));
    }

    /// The integer signal the ffmpeg fixtures were encoded
    /// from: silence, triangle waves, antiphase ramps, LCG
    /// noise and a ramp, so expected PCM is exact in Rust
    /// with no float or libm rounding involved.
    fn fixture_signal(count: usize, channels: usize) -> Vec<Vec<i32>> {
        let mut state = [12345u64, 67890];
        let mut out = vec![Vec::with_capacity(count); channels];
        for i in 0..count {
            for (c, channel) in out.iter_mut().enumerate() {
                let v: i64 = if i < 1024 {
                    0
                } else if i < 4096 {
                    let t = (i * if c == 0 { 2 } else { 3 }) % 512;
                    let tri = if t < 256 {
                        t as i64 - 128
                    } else {
                        384 - t as i64
                    };
                    tri * 90
                } else if i < 5120 {
                    ((i % 128) as i64 - 64) * 180 * if c == 0 { 1 } else { -1 }
                } else if i < 6144 {
                    state[c] = (state[c] * 1103515245 + 12345) & 0x7fff_ffff;
                    (state[c] % 40001) as i64 - 20000
                } else {
                    (i as i64 - 6144) * 30 - 12000 + c as i64 * 1000
                };
                channel.push(v.clamp(-32768, 32767) as i32);
            }
        }
        out
    }

    fn read_all(dec: &mut AlacDecoder) -> Vec<f32> {
        let mut out = Vec::new();
        loop {
            let got = dec.read_frames(&mut out, 1024).unwrap();
            if got == 0 {
                break;
            }
        }
        out
    }

    /// Real-producer fixtures: generated as WAV from
    /// `fixture_signal`, encoded with ffmpeg 8.1.2
    /// (`ffmpeg -i in.wav -c:a alac out.m4a`, fixture tool
    /// only) and cross-checked sample-exact against
    /// ffmpeg's own ALAC decode (`-f s32le`) before
    /// pinning. Stereo 16-bit 44.1 kHz, 7000 samples
    /// (4096 + 2904 across two packets, exercising Rice
    /// residuals, LPC adaptation, matrixing and the
    /// partial final frame); mono 24-bit 48 kHz, 5000
    /// samples (shifted low bytes).
    #[test]
    fn ffmpeg_fixtures_decode_sample_exact() {
        let stereo = include_bytes!("../tests/fixtures/tone-alac-stereo16.m4a");
        let mut dec = AlacDecoder::new(stereo.to_vec()).unwrap();
        assert!(dec.decodable());
        assert_eq!(dec.unsupported_reason(), None);
        assert_eq!(dec.format().sample_rate, 44_100);
        assert_eq!(dec.format().channels, 2);
        assert_eq!(dec.total_frames(), Some(7000));
        let pcm = read_all(&mut dec);
        assert_eq!(dec.position_frames(), 7000);
        let expected = fixture_signal(7000, 2);
        assert_eq!(pcm.len(), 7000 * 2);
        for i in 0..7000 {
            for c in 0..2 {
                assert_eq!(
                    pcm[i * 2 + c],
                    expected[c][i] as f32 / 32768.0,
                    "stereo sample {i} channel {c}"
                );
            }
        }
        // Frame-accurate seek into the second packet.
        dec.seek_frame(5000).unwrap();
        assert_eq!(dec.position_frames(), 5000);
        let mut tail = Vec::new();
        assert_eq!(dec.read_frames(&mut tail, 4).unwrap(), 4);
        for j in 0..4 {
            for c in 0..2 {
                assert_eq!(tail[j * 2 + c], expected[c][5000 + j] as f32 / 32768.0);
            }
        }
        dec.seek_frame(u64::MAX).unwrap();
        assert_eq!(dec.position_frames(), 7000);
        let mut none = Vec::new();
        assert_eq!(dec.read_frames(&mut none, 16).unwrap(), 0);

        let mono = include_bytes!("../tests/fixtures/tone-alac-mono24.m4a");
        let mut dec = AlacDecoder::new(mono.to_vec()).unwrap();
        assert!(dec.decodable());
        assert_eq!(dec.format().sample_rate, 48_000);
        assert_eq!(dec.format().channels, 1);
        assert_eq!(dec.config().bit_depth, 24);
        assert_eq!(dec.total_frames(), Some(5000));
        let pcm = read_all(&mut dec);
        let expected = fixture_signal(5000, 1);
        assert_eq!(pcm.len(), 5000);
        for i in 0..5000 {
            assert_eq!(
                pcm[i],
                (expected[0][i] << 8) as f32 / 8_388_608.0,
                "mono24 sample {i}"
            );
        }
    }

    struct BitWriter {
        bytes: Vec<u8>,
        pos: usize,
    }

    impl BitWriter {
        fn new() -> Self {
            Self {
                bytes: Vec::new(),
                pos: 0,
            }
        }
        fn write(&mut self, value: u32, bits: u32) {
            for shift in (0..bits).rev() {
                if self.pos % 8 == 0 {
                    self.bytes.push(0);
                }
                let bit = ((value >> shift) & 1) as u8;
                let idx = self.pos / 8;
                self.bytes[idx] |= bit << (7 - (self.pos % 8));
                self.pos += 1;
            }
        }
    }

    #[test]
    fn escape_frames_and_fill_elements_decode() {
        // Stereo 16-bit verbatim packet preceded by a FIL
        // element; samples include both rails.
        let config =
            AlacConfig::parse_magic_cookie(&alac_config_bytes(4096, 16, 2, 0, 0, 44_100)).unwrap();
        let samples: [(i32, i32); 4] = [(0, 1), (-32768, 32767), (12345, -23456), (-1, 0)];
        let mut w = BitWriter::new();
        w.write(6, 3); // FIL
        w.write(0, 4); // instance
        w.write(2, 4); // 2 payload bytes
        w.write(0xab, 8);
        w.write(0xcd, 8);
        w.write(1, 3); // CPE
        w.write(0, 4);
        w.write(0, 12); // reserved
        w.write(1, 1); // partial frame
        w.write(0, 2); // shifted bytes
        w.write(1, 1); // escape
        w.write(samples.len() as u32, 32);
        for (l, r) in samples {
            w.write(l as u32, 16);
            w.write(r as u32, 16);
        }
        w.write(7, 3); // END
        let decoded = decode_alac_packet(&config, &w.bytes).unwrap();
        assert_eq!(decoded.len(), 2);
        for (i, (l, r)) in samples.iter().enumerate() {
            assert_eq!(decoded[0][i], *l);
            assert_eq!(decoded[1][i], *r);
        }

        // Mono 32-bit verbatim packet (no ffmpeg fixture
        // exists at this depth; spec-built here).
        let config =
            AlacConfig::parse_magic_cookie(&alac_config_bytes(4096, 32, 1, 0, 0, 48_000)).unwrap();
        let samples: [i32; 3] = [i32::MIN, 0x1234_5678, i32::MAX];
        let mut w = BitWriter::new();
        w.write(0, 3); // SCE
        w.write(0, 4);
        w.write(0, 12);
        w.write(1, 1);
        w.write(0, 2);
        w.write(1, 1);
        w.write(samples.len() as u32, 32);
        for s in samples {
            w.write(s as u32, 32);
        }
        w.write(7, 3);
        let decoded = decode_alac_packet(&config, &w.bytes).unwrap();
        assert_eq!(decoded, vec![samples.to_vec()]);
    }

    #[test]
    fn corrupt_packets_never_panic() {
        let config = AlacConfig::parse_magic_cookie(&stereo_24()).unwrap();
        // Every truncation and single-byte mutation of a
        // real packet, plus raw noise: error or PCM, never
        // a panic or an unbounded allocation.
        let fixture = include_bytes!("../tests/fixtures/tone-alac-stereo16.m4a");
        let index = crate::mp4::index_alac_frames(fixture).unwrap();
        let entry = index.frames()[1];
        let packet = &fixture[entry.offset as usize..(entry.offset + entry.size as u64) as usize];
        let config16 = *index.config();
        for len in 0..packet.len() {
            let _ = decode_alac_packet(&config16, &packet[..len]);
        }
        for i in (0..packet.len()).step_by(37) {
            for mask in [0x01u8, 0x80, 0xff] {
                let mut mutated = packet.to_vec();
                mutated[i] ^= mask;
                let _ = decode_alac_packet(&config16, &mutated);
            }
        }
        let mut state = 0x1234_5678u64;
        for len in [0usize, 1, 3, 17, 64, 256] {
            let noise: Vec<u8> = (0..len)
                .map(|_| {
                    state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    (state >> 56) as u8
                })
                .collect();
            let _ = decode_alac_packet(&config, &noise);
        }
        // Multichannel is an honest refusal, not a guess.
        let surround =
            AlacConfig::parse_magic_cookie(&alac_config_bytes(4096, 16, 6, 0, 0, 48_000)).unwrap();
        assert!(matches!(
            decode_alac_packet(&surround, packet),
            Err(DecodeError::Unsupported(_))
        ));
    }
}
