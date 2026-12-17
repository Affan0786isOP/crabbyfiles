//! ALAC (Apple Lossless) configuration parsing and the
//! indexed-only decoder for ALAC-in-MP4/M4A.
//!
//! Audit state this module closes: ALAC previously existed
//! only as a sample-entry label in [`crate::mp4`] — the
//! `alac` config box was read for four fields (bit depth,
//! channels, average bitrate, sample rate) inline, with no
//! config type, no validation of the rest of the magic
//! cookie, and no frame index, so an ALAC M4A probed with a
//! codec name but had no exact sample count or seek map.
//!
//! What is real here: the full `ALACSpecificConfig` magic
//! cookie (Apple's `ALACMagicCookieDescription`: the
//! mandatory 24-byte config, the optional 24-byte
//! `ALACChannelLayoutInfo` `chan` section, and the legacy
//! `frma` + `alac` atom + terminator wrapping some encoders
//! vend), surfaced on the probe track by [`crate::mp4`],
//! plus a sample-table frame index
//! ([`crate::mp4::index_alac_frames`]: per-frame file
//! offset/size/chunk, decode-time durations from `stts`,
//! exact coded-sample accounting and sample/second seek
//! cues, mirroring the ADTS AAC index in [`crate::aac`]).
//!
//! What is not: PCM synthesis. The ALAC bitstream itself
//! (element headers, Rice/Golomb residual coding, LPC
//! prediction, stereo matrixing) is not decoded, and
//! nothing here pretends otherwise — [`AlacDecoder`] is
//! indexed-only (`decodable()` is false, `read_frames`
//! returns an honest `Unsupported` naming the missing
//! stage), exactly like ADTS AAC and Ogg Opus. Frame
//! payloads are located by the sample tables but never
//! interpreted, so a corrupt payload cannot be detected
//! here; only table/config inconsistencies are reported.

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
// Indexed-only decoder
// ------------------------------------------------------------------

/// ALAC-in-MP4/M4A as a [`Decoder`]: the magic cookie and
/// the sample-table frame index are real (exact coded
/// sample count, duration and seek position); PCM
/// synthesis is not implemented and `read_frames` says so
/// instead of emitting silence.
pub struct AlacDecoder {
    index: AlacFrameIndex,
    position_sample: u64,
}

impl AlacDecoder {
    pub fn new(data: Vec<u8>) -> DecodeResult<Self> {
        let index = crate::mp4::index_alac_frames(&data).map_err(|e| match e {
            crate::mp4::Mp4Error::Invalid(m) => DecodeError::Invalid(m),
            crate::mp4::Mp4Error::Unsupported(m) => DecodeError::Unsupported(m),
            crate::mp4::Mp4Error::Io(m) => DecodeError::Invalid(m),
        })?;
        Ok(Self {
            index,
            position_sample: 0,
        })
    }

    pub fn index(&self) -> &AlacFrameIndex {
        &self.index
    }

    pub fn config(&self) -> &AlacConfig {
        self.index.config()
    }

    fn synthesis_gap(&self) -> String {
        let config = self.index.config();
        format!(
            "ALAC PCM synthesis is not implemented yet ({} Hz, {} ch, {}; \
             frames are indexed for duration/seek; Rice/Golomb residual \
             decoding, LPC prediction and stereo matrixing are the \
             missing stage)",
            config.sample_rate,
            config.channels,
            config.describe()
        )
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
        // Seek lands on the containing frame's first sample:
        // without synthesis there is no finer honest position.
        self.position_sample = if frame >= self.index.total_samples() {
            self.index.total_samples()
        } else {
            self.index.cue_for_sample(frame).sample
        };
        Ok(())
    }
    fn read_frames(&mut self, _out: &mut Vec<f32>, _max_frames: usize) -> DecodeResult<usize> {
        Err(DecodeError::Unsupported(self.synthesis_gap()))
    }
    fn decodable(&self) -> bool {
        false
    }
    fn unsupported_reason(&self) -> Option<String> {
        Some(self.synthesis_gap())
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
}
