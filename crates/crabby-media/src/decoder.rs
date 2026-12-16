//! Pure-Rust audio decoding: WAV/PCM, FLAC, Ogg FLAC, Ogg
//! Vorbis (floor 1), and MPEG Layers I/II decode to interleaved
//! f32 PCM; MP3 (Layer III) and Ogg Opus are parsed/indexed
//! (duration + tags + seek map) but not synthesized yet — that
//! limit is reported, never faked.
//!
//! No external crates (ADR 0002): RIFF, FLAC (RFC 9639) and MPEG
//! audio frame headers are parsed by hand. Decoders are streaming
//! where the format allows it (WAV seeks in the file; FLAC frames
//! are decoded on demand from an in-memory image so seek is a frame
//! jump; MP3 builds a frame index).
//!
//! Position is always counted in *decoded frames* (one frame = one
//! sample per channel), so transport position/seek tie to real
//! samples, not wall-clock guesses.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use crate::flac::FlacDecoder;
use crate::mp3::Mp3Index;
use crate::ogg::OggDecoder;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioFormat {
    pub fn frames_to_secs(&self, frames: u64) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            frames as f64 / self.sample_rate as f64
        }
    }
    pub fn secs_to_frames(&self, secs: f64) -> u64 {
        if secs <= 0.0 || !secs.is_finite() {
            0
        } else {
            (secs * self.sample_rate as f64).round() as u64
        }
    }
}

#[derive(Debug)]
pub enum DecodeError {
    Io(io::Error),
    /// Recognized container/codec we do not decode (yet). The string
    /// is user-facing and must say plainly what is missing.
    Unsupported(String),
    /// Corrupt/truncated input. Decoders must return this, not panic.
    Invalid(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Io(e) => write!(f, "read error: {e}"),
            DecodeError::Unsupported(m) => write!(f, "unsupported: {m}"),
            DecodeError::Invalid(m) => write!(f, "invalid audio: {m}"),
        }
    }
}
impl std::error::Error for DecodeError {}
impl From<io::Error> for DecodeError {
    fn from(e: io::Error) -> Self {
        DecodeError::Io(e)
    }
}

pub type DecodeResult<T> = Result<T, DecodeError>;

/// A streaming PCM source. `read_frames` appends interleaved f32
/// samples in [-1, 1] to `out` and returns frames appended
/// (0 = end of stream).
pub trait Decoder: Send {
    fn codec_name(&self) -> &'static str;
    fn format(&self) -> AudioFormat;
    /// Total frames when known from the container/index.
    fn total_frames(&self) -> Option<u64>;
    /// Frames decoded so far (the read cursor, in frames).
    fn position_frames(&self) -> u64;
    fn seek_frame(&mut self, frame: u64) -> DecodeResult<()>;
    fn read_frames(&mut self, out: &mut Vec<f32>, max_frames: usize) -> DecodeResult<usize>;
    /// True when PCM synthesis is implemented for this stream.
    /// Indexed-only codecs (MP3 Layer III, Opus, floor-0 Vorbis) return false and
    /// name the missing stage in `unsupported_reason`.
    fn decodable(&self) -> bool {
        true
    }
    fn unsupported_reason(&self) -> Option<String> {
        None
    }

    fn duration_secs(&self) -> Option<f64> {
        self.total_frames().map(|f| self.format().frames_to_secs(f))
    }
    fn position_secs(&self) -> f64 {
        self.format().frames_to_secs(self.position_frames())
    }
}

/// Sniff magic bytes and open the right decoder. Extension is only a
/// hint for MP3 files without ID3 (frame sync decides).
pub fn open_decoder(path: &Path) -> DecodeResult<Box<dyn Decoder>> {
    let mut file = File::open(path)?;
    let mut head = [0u8; 16];
    let n = read_up_to(&mut file, &mut head)?;
    let head = &head[..n];
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE"
        || head.len() >= 12 && &head[0..4] == b"RF64" && &head[8..12] == b"WAVE"
        || head.len() >= 12 && &head[0..4] == b"RIFX" && &head[8..12] == b"WAVE"
    {
        file.seek(SeekFrom::Start(0))?;
        return Ok(Box::new(WavDecoder::new(file)?));
    }
    if head.starts_with(b"fLaC") {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut bytes)?;
        return Ok(Box::new(FlacDecoder::new(bytes)?));
    }
    if head.starts_with(b"ID3") || (head.len() >= 2 && head[0] == 0xFF && head[1] & 0xE0 == 0xE0) {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut bytes)?;
        return Ok(Box::new(Mp3Index::new(bytes)?));
    }
    if head.starts_with(b"OggS") {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut bytes)?;
        return Ok(Box::new(OggDecoder::new(bytes)?));
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        return Err(DecodeError::Unsupported(
            "MP4/M4A (AAC) decoding is not implemented yet".into(),
        ));
    }
    if head.starts_with(b"FORM") {
        return Err(DecodeError::Unsupported(
            "AIFF decoding is not implemented yet".into(),
        ));
    }
    Err(DecodeError::Unsupported(format!(
        "no decoder for {} (WAV, FLAC, Ogg FLAC/Vorbis and MPEG Layers I/II decode; MP3 and Ogg Opus are indexed only)",
        path.display()
    )))
}

fn read_up_to(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    Ok(filled)
}

/// Container facts without decoding the whole stream.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioInfo {
    pub codec: &'static str,
    pub format: AudioFormat,
    pub total_frames: Option<u64>,
    pub duration_secs: Option<f64>,
    /// True when PCM synthesis is implemented for this file.
    pub decodable: bool,
    /// Why synthesis is unavailable, when `decodable` is false.
    pub unsupported_reason: Option<String>,
}

pub fn probe_audio(path: &Path) -> DecodeResult<AudioInfo> {
    let dec = open_decoder(path)?;
    Ok(AudioInfo {
        codec: dec.codec_name(),
        format: dec.format(),
        total_frames: dec.total_frames(),
        duration_secs: dec.duration_secs(),
        decodable: dec.decodable(),
        unsupported_reason: dec.unsupported_reason(),
    })
}

/// Decode (up to `max_frames`) and reduce to min/max peak buckets
/// for waveform display. Returns (peaks, format, total_frames).
/// Buckets cover the whole track when its length is known.
pub fn waveform_peaks(
    path: &Path,
    buckets: usize,
) -> DecodeResult<(Vec<(f32, f32)>, AudioFormat, Option<u64>)> {
    let mut dec = open_decoder(path)?;
    let format = dec.format();
    let total = dec.total_frames();
    let buckets = buckets.max(1);
    let mut peaks = vec![(0.0f32, 0.0f32); buckets];
    // Unknown length: bucket by a provisional 3-minute span, then
    // the caller just draws what filled. Known length: exact map.
    let span = total.unwrap_or(format.sample_rate as u64 * 180).max(1);
    let mut buf: Vec<f32> = Vec::new();
    let mut frame_pos: u64 = 0;
    loop {
        buf.clear();
        let got = dec.read_frames(&mut buf, 8192)?;
        if got == 0 {
            break;
        }
        let ch = format.channels.max(1) as usize;
        for i in 0..got {
            let bucket = ((frame_pos + i as u64) * buckets as u64 / span) as usize;
            if bucket >= buckets {
                break;
            }
            // Peak across channels for this frame.
            let mut lo = 0.0f32;
            let mut hi = 0.0f32;
            for c in 0..ch {
                let s = buf[i * ch + c];
                lo = lo.min(s);
                hi = hi.max(s);
            }
            let p = &mut peaks[bucket];
            p.0 = p.0.min(lo);
            p.1 = p.1.max(hi);
        }
        frame_pos += got as u64;
    }
    Ok((peaks, format, total))
}

// ---------- WAV / PCM ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WavEncoding {
    Int,
    Float,
    MuLaw,
    ALaw,
}

/// Streaming RIFF/RF64/RIFX WAV decoder over any Read+Seek.
/// Supports PCM integer 8/16/24/32, IEEE float 32/64, mu-law and
/// A-law, WAVE_FORMAT_EXTENSIBLE subformats, and RF64 `ds64` sizes.
/// Multi-`data` files use the first data chunk (standard practice).
pub struct WavDecoder<R: Read + Seek> {
    reader: R,
    format: AudioFormat,
    encoding: WavEncoding,
    bits_per_sample: u16,
    bytes_per_frame: usize,
    big_endian: bool,
    data_start: u64,
    data_len: u64,
    position: u64, // frames
    scratch: Vec<u8>,
}

impl<R: Read + Seek> WavDecoder<R> {
    pub fn new(mut reader: R) -> DecodeResult<Self> {
        let mut riff = [0u8; 12];
        reader
            .read_exact(&mut riff)
            .map_err(|_| DecodeError::Invalid("truncated WAV header".into()))?;
        let big_endian = &riff[0..4] == b"RIFX";
        let rf64 = &riff[0..4] == b"RF64";
        if !(&riff[0..4] == b"RIFF" || rf64 || big_endian) || &riff[8..12] != b"WAVE" {
            return Err(DecodeError::Invalid("not a WAV file".into()));
        }
        let u32e = |b: &[u8]| -> u32 {
            if big_endian {
                u32::from_be_bytes([b[0], b[1], b[2], b[3]])
            } else {
                u32::from_le_bytes([b[0], b[1], b[2], b[3]])
            }
        };
        let u16e = |b: &[u8]| -> u16 {
            if big_endian {
                u16::from_be_bytes([b[0], b[1]])
            } else {
                u16::from_le_bytes([b[0], b[1]])
            }
        };

        let mut fmt: Option<(WavEncoding, AudioFormat, u16, u16)> = None; // enc, format, bits, block_align
        let mut ds64_data_len: Option<u64> = None;
        let mut data: Option<(u64, u64)> = None;

        loop {
            let chunk_pos = reader.stream_position()?;
            let mut header = [0u8; 8];
            if reader.read_exact(&mut header).is_err() {
                break; // EOF: whatever we have decides below
            }
            let id = [header[0], header[1], header[2], header[3]];
            let size = u32e(&header[4..8]) as u64;
            let body = chunk_pos + 8;
            match &id {
                b"fmt " => {
                    let take = size.min(1024) as usize;
                    let mut buf = vec![0u8; take];
                    reader
                        .read_exact(&mut buf)
                        .map_err(|_| DecodeError::Invalid("truncated fmt chunk".into()))?;
                    if buf.len() < 16 {
                        return Err(DecodeError::Invalid("fmt chunk too small".into()));
                    }
                    let mut audio_format = u16e(&buf[0..2]);
                    let channels = u16e(&buf[2..4]);
                    let sample_rate = u32e(&buf[4..8]);
                    let block_align = u16e(&buf[12..14]);
                    let mut bits = u16e(&buf[14..16]);
                    if audio_format == 0xFFFE {
                        // WAVE_FORMAT_EXTENSIBLE: SubFormat GUID at 24,
                        // first two bytes are the real format tag; valid
                        // bits at offset 18.
                        if buf.len() >= 40 {
                            let valid_bits = u16e(&buf[18..20]);
                            if valid_bits > 0 {
                                bits = valid_bits;
                            }
                            audio_format = u16::from_le_bytes([buf[24], buf[25]]);
                        }
                    }
                    let encoding = match audio_format {
                        1 => WavEncoding::Int,
                        3 => WavEncoding::Float,
                        6 => WavEncoding::ALaw,
                        7 => WavEncoding::MuLaw,
                        other => {
                            return Err(DecodeError::Unsupported(format!(
                                "WAV format tag {other} (only PCM/float/mu-law/A-law decode)"
                            )))
                        }
                    };
                    if channels == 0 || sample_rate == 0 {
                        return Err(DecodeError::Invalid(
                            "WAV fmt has zero channels/rate".into(),
                        ));
                    }
                    fmt = Some((
                        encoding,
                        AudioFormat {
                            sample_rate,
                            channels,
                        },
                        bits,
                        block_align,
                    ));
                    reader.seek(SeekFrom::Start(body + size + (size & 1)))?;
                }
                b"ds64" => {
                    // RF64: riffSize(8) dataSize(8) sampleCount(8) ...
                    let mut buf = [0u8; 24];
                    let take = size.min(24) as usize;
                    reader
                        .read_exact(&mut buf[..take])
                        .map_err(|_| DecodeError::Invalid("truncated ds64 chunk".into()))?;
                    if take >= 16 {
                        ds64_data_len = Some(u64::from_le_bytes([
                            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
                        ]));
                    }
                    reader.seek(SeekFrom::Start(body + size + (size & 1)))?;
                }
                b"data" => {
                    let len = if rf64 && size == 0xFFFF_FFFF {
                        ds64_data_len.unwrap_or(0)
                    } else {
                        size
                    };
                    data = Some((body, len));
                    break; // first data chunk wins; fmt must precede it
                }
                _ => {
                    reader.seek(SeekFrom::Start(body + size + (size & 1)))?;
                }
            }
        }

        let (encoding, format, bits, block_align) =
            fmt.ok_or_else(|| DecodeError::Invalid("WAV has no fmt chunk".into()))?;
        let (data_start, data_len) =
            data.ok_or_else(|| DecodeError::Invalid("WAV has no data chunk".into()))?;
        let bytes_per_sample = match encoding {
            WavEncoding::MuLaw | WavEncoding::ALaw => 1,
            _ => ((bits as usize) + 7) / 8,
        };
        if bytes_per_sample == 0 {
            return Err(DecodeError::Invalid("WAV bits_per_sample is 0".into()));
        }
        let natural_frame = bytes_per_sample * format.channels as usize;
        // Trust block_align when it is at least the natural frame
        // (some encoders pad); otherwise use the natural size.
        let bytes_per_frame = if (block_align as usize) >= natural_frame {
            block_align as usize
        } else {
            natural_frame
        };
        reader.seek(SeekFrom::Start(data_start))?;
        Ok(Self {
            reader,
            format,
            encoding,
            bits_per_sample: bits,
            bytes_per_frame,
            big_endian,
            data_start,
            data_len,
            position: 0,
            scratch: Vec::new(),
        })
    }

    fn total(&self) -> u64 {
        self.data_len / self.bytes_per_frame as u64
    }

    fn convert(&self, bytes: &[u8], out: &mut Vec<f32>) {
        let ch = self.format.channels as usize;
        let bps = match self.encoding {
            WavEncoding::MuLaw | WavEncoding::ALaw => 1,
            _ => ((self.bits_per_sample as usize) + 7) / 8,
        };
        let frames = bytes.len() / self.bytes_per_frame;
        out.reserve(frames * ch);
        for f in 0..frames {
            let frame = &bytes[f * self.bytes_per_frame..];
            for c in 0..ch {
                let s = &frame[c * bps..c * bps + bps];
                let v = match self.encoding {
                    WavEncoding::MuLaw => mulaw_to_f32(s[0]),
                    WavEncoding::ALaw => alaw_to_f32(s[0]),
                    WavEncoding::Float => {
                        if bps == 4 {
                            let bits = if self.big_endian {
                                u32::from_be_bytes([s[0], s[1], s[2], s[3]])
                            } else {
                                u32::from_le_bytes([s[0], s[1], s[2], s[3]])
                            };
                            f32::from_bits(bits)
                        } else if bps == 8 {
                            let mut b = [0u8; 8];
                            b.copy_from_slice(s);
                            let v = if self.big_endian {
                                f64::from_be_bytes(b)
                            } else {
                                f64::from_le_bytes(b)
                            };
                            v as f32
                        } else {
                            0.0
                        }
                    }
                    WavEncoding::Int => match bps {
                        // 8-bit WAV PCM is unsigned.
                        1 => (s[0] as f32 - 128.0) / 128.0,
                        2 => {
                            let v = if self.big_endian {
                                i16::from_be_bytes([s[0], s[1]])
                            } else {
                                i16::from_le_bytes([s[0], s[1]])
                            };
                            v as f32 / 32768.0
                        }
                        3 => {
                            let v = if self.big_endian {
                                ((s[0] as i32) << 24) | ((s[1] as i32) << 16) | ((s[2] as i32) << 8)
                            } else {
                                ((s[2] as i32) << 24) | ((s[1] as i32) << 16) | ((s[0] as i32) << 8)
                            };
                            v as f32 / 2147483648.0
                        }
                        4 => {
                            let v = if self.big_endian {
                                i32::from_be_bytes([s[0], s[1], s[2], s[3]])
                            } else {
                                i32::from_le_bytes([s[0], s[1], s[2], s[3]])
                            };
                            v as f32 / 2147483648.0
                        }
                        _ => 0.0,
                    },
                };
                out.push(v.clamp(-1.0, 1.0));
            }
        }
    }
}

impl<R: Read + Seek + Send> Decoder for WavDecoder<R> {
    fn codec_name(&self) -> &'static str {
        "WAV/PCM"
    }
    fn format(&self) -> AudioFormat {
        self.format
    }
    fn total_frames(&self) -> Option<u64> {
        Some(self.total())
    }
    fn position_frames(&self) -> u64 {
        self.position
    }
    fn seek_frame(&mut self, frame: u64) -> DecodeResult<()> {
        let frame = frame.min(self.total());
        self.reader.seek(SeekFrom::Start(
            self.data_start + frame * self.bytes_per_frame as u64,
        ))?;
        self.position = frame;
        Ok(())
    }
    fn read_frames(&mut self, out: &mut Vec<f32>, max_frames: usize) -> DecodeResult<usize> {
        let remaining = self.total().saturating_sub(self.position);
        let want = (max_frames as u64).min(remaining) as usize;
        if want == 0 {
            return Ok(0);
        }
        let want_bytes = want * self.bytes_per_frame;
        self.scratch.resize(want_bytes, 0);
        let mut filled = 0;
        while filled < want_bytes {
            match self.reader.read(&mut self.scratch[filled..want_bytes])? {
                0 => break, // truncated data chunk: decode what exists
                n => filled += n,
            }
        }
        let frames = filled / self.bytes_per_frame;
        // Take scratch out to satisfy the borrow checker.
        let bytes = std::mem::take(&mut self.scratch);
        self.convert(&bytes[..frames * self.bytes_per_frame], out);
        self.scratch = bytes;
        self.position += frames as u64;
        Ok(frames)
    }
}

/// G.711 mu-law expansion (standard table-free form).
fn mulaw_to_f32(byte: u8) -> f32 {
    let b = !byte;
    let sign = if b & 0x80 != 0 { -1.0 } else { 1.0 };
    let exponent = ((b >> 4) & 0x07) as i32;
    let mantissa = (b & 0x0F) as i32;
    let sample = ((mantissa << 3) + 0x84) << exponent;
    sign * (sample - 0x84) as f32 / 32124.0
}

/// G.711 A-law expansion.
fn alaw_to_f32(byte: u8) -> f32 {
    let b = byte ^ 0x55;
    let sign = if b & 0x80 != 0 { -1.0 } else { 1.0 };
    let exponent = ((b >> 4) & 0x07) as i32;
    let mantissa = (b & 0x0F) as i32;
    let sample = if exponent == 0 {
        (mantissa << 4) + 8
    } else {
        ((mantissa << 4) + 0x108) << (exponent - 1)
    };
    sign * sample as f32 / 32256.0
}

#[cfg(test)]
pub(crate) mod test_fixtures {
    /// Minimal WAV writer for generated fixtures.
    pub fn wav_bytes(
        sample_rate: u32,
        channels: u16,
        bits: u16,
        format_tag: u16,
        data: &[u8],
    ) -> Vec<u8> {
        let block_align = channels * ((bits + 7) / 8);
        let byte_rate = sample_rate * block_align as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&format_tag.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    pub fn wav_i16(sample_rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let mut data = Vec::new();
        for s in samples {
            data.extend_from_slice(&s.to_le_bytes());
        }
        wav_bytes(sample_rate, channels, 16, 1, &data)
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::*;
    use super::*;
    use std::io::Cursor;

    fn decode_all(bytes: Vec<u8>) -> (AudioFormat, Vec<f32>) {
        let mut dec = WavDecoder::new(Cursor::new(bytes)).unwrap();
        let format = dec.format();
        let mut out = Vec::new();
        loop {
            let n = dec.read_frames(&mut out, 64).unwrap();
            if n == 0 {
                break;
            }
        }
        (format, out)
    }

    #[test]
    fn wav_i16_stereo_exact_and_seek() {
        let samples: Vec<i16> = (0..1000)
            .map(|i| ((i * 37) % 60000 - 30000) as i16)
            .collect();
        let bytes = wav_i16(44100, 2, &samples);
        let mut dec = WavDecoder::new(Cursor::new(bytes)).unwrap();
        assert_eq!(dec.format().sample_rate, 44100);
        assert_eq!(dec.total_frames(), Some(500));
        assert!((dec.duration_secs().unwrap() - 500.0 / 44100.0).abs() < 1e-9);
        let mut out = Vec::new();
        assert_eq!(dec.read_frames(&mut out, 10).unwrap(), 10);
        assert_eq!(dec.position_frames(), 10);
        for i in 0..20 {
            assert_eq!(out[i], samples[i] as f32 / 32768.0);
        }
        // Seek lands on the exact sample.
        dec.seek_frame(250).unwrap();
        out.clear();
        assert_eq!(dec.read_frames(&mut out, 1).unwrap(), 1);
        assert_eq!(out[0], samples[500] as f32 / 32768.0);
        assert_eq!(dec.position_frames(), 251);
        // Seek past end clamps; read is EOF.
        dec.seek_frame(99999).unwrap();
        out.clear();
        assert_eq!(dec.read_frames(&mut out, 10).unwrap(), 0);
    }

    #[test]
    fn wav_formats_8_24_32_float_mulaw() {
        // 8-bit unsigned
        let (_, out) = decode_all(wav_bytes(8000, 1, 8, 1, &[0, 128, 255]));
        assert_eq!(out, vec![-1.0, 0.0, 127.0 / 128.0]);
        // 24-bit
        let data = [0x00, 0x00, 0x40, 0x00, 0x00, 0xC0]; // +0.5, -0.5
        let (_, out) = decode_all(wav_bytes(48000, 1, 24, 1, &data));
        assert_eq!(out, vec![0.5, -0.5]);
        // float32
        let mut data = Vec::new();
        data.extend_from_slice(&0.25f32.to_le_bytes());
        data.extend_from_slice(&(-0.75f32).to_le_bytes());
        let (_, out) = decode_all(wav_bytes(48000, 1, 32, 3, &data));
        assert_eq!(out, vec![0.25, -0.75]);
        // mu-law silence is 0xFF, max negative 0x00
        let (_, out) = decode_all(wav_bytes(8000, 1, 8, 7, &[0xFF, 0x00, 0x80]));
        assert_eq!(out[0], 0.0);
        assert!(out[1] < -0.99 && out[2] > 0.99);
        // A-law silence 0xD5
        let (_, out) = decode_all(wav_bytes(8000, 1, 8, 6, &[0xD5]));
        assert!(out[0].abs() < 0.001);
    }

    #[test]
    fn wav_rejects_garbage_and_unsupported() {
        assert!(WavDecoder::new(Cursor::new(b"NOPE not wav at all".to_vec())).is_err());
        assert!(WavDecoder::new(Cursor::new(Vec::new())).is_err());
        // Format tag 0x2000 (AC-3 in WAV) is honestly unsupported.
        let bytes = wav_bytes(48000, 2, 16, 0x2000, &[0; 8]);
        match WavDecoder::new(Cursor::new(bytes)) {
            Err(DecodeError::Unsupported(m)) => assert!(m.contains("8192")),
            other => panic!("expected Unsupported, got {:?}", other.map(|_| ())),
        }
        // Truncated data chunk decodes what exists, no panic.
        let mut bytes = wav_i16(44100, 1, &[1000, -1000, 2000]);
        bytes.truncate(bytes.len() - 3);
        let (_, out) = decode_all(bytes);
        assert_eq!(out.len(), 1); // 3 of 6 data bytes remain
    }

    #[test]
    fn wav_extensible_and_extra_chunks() {
        // fmt extensible (tag 0xFFFE, subformat PCM) + a LIST chunk
        // before data.
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&0xFFFEu16.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes()); // channels
        fmt.extend_from_slice(&22050u32.to_le_bytes());
        fmt.extend_from_slice(&(22050u32 * 2).to_le_bytes());
        fmt.extend_from_slice(&2u16.to_le_bytes()); // block align
        fmt.extend_from_slice(&16u16.to_le_bytes()); // bits
        fmt.extend_from_slice(&22u16.to_le_bytes()); // cbSize
        fmt.extend_from_slice(&16u16.to_le_bytes()); // valid bits
        fmt.extend_from_slice(&0u32.to_le_bytes()); // channel mask
        fmt.extend_from_slice(&1u16.to_le_bytes()); // subformat = PCM
        fmt.extend_from_slice(&[0u8; 14]); // rest of GUID
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
        out.extend_from_slice(&fmt);
        out.extend_from_slice(b"LIST");
        out.extend_from_slice(&5u32.to_le_bytes());
        out.extend_from_slice(b"hello");
        out.push(0); // word align pad
        out.extend_from_slice(b"data");
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&16384i16.to_le_bytes());
        out.extend_from_slice(&(-16384i16).to_le_bytes());
        let (format, samples) = decode_all(out);
        assert_eq!(format.sample_rate, 22050);
        assert_eq!(samples, vec![0.5, -0.5]);
    }
}
