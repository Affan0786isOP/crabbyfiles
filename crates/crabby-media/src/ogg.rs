//! Ogg container demux + Vorbis/Opus indexing — *not* synthesis.
//!
//! Honest capability statement: Vorbis I and Opus (SILK+CELT) PCM
//! synthesis are **not** implemented in this branch. What is real
//! here, and tested against encoder-produced fixtures:
//! - Ogg page parsing with CRC-32 validation (Ogg polynomial),
//!   packet reassembly across pages, sequence-gap accounting,
//!   granule positions, BOS/EOS, chained/multiplexed detection;
//! - Vorbis identification + comment headers (channels, rate,
//!   bitrates, block sizes, tags) and setup-header structure
//!   counts (codebooks/floors/residues/mappings/modes);
//! - OpusHead/OpusTags, TOC-byte mode/bandwidth/frame-duration
//!   parsing, per-packet duration accounting, pre-skip handling,
//!   granule-based total duration at 48 kHz;
//! - FLAC-in-Ogg and unknown-codec identification.
//!
//! `read_frames` returns a precise `Unsupported` naming the
//! missing synthesis stage. No silence or guessed PCM is ever
//! produced. Duration/format/tags are exact container facts, so
//! the library and probe surfaces stay truthful for these files.

use crate::decoder::{AudioFormat, DecodeError, DecodeResult, Decoder};

/// Ogg CRC-32 (polynomial 0x04c11db7, no reflection, init 0).
pub fn ogg_crc32(data: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
        }
    }
    crc
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OggPacket {
    pub data: Vec<u8>,
    /// Granule of the page that completed this packet, when the
    /// packet ends a page (else None / -1 pages).
    pub granule: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OggStreamInfo {
    pub serial: u32,
    pub pages: usize,
    pub packets: usize,
    pub crc_errors: usize,
    pub sequence_gaps: usize,
    pub last_granule: Option<i64>,
    pub eos: bool,
}

#[derive(Clone, Debug)]
pub struct OggDemux {
    pub packets: Vec<OggPacket>,
    pub stream: OggStreamInfo,
    /// Additional serials seen (multiplexed/chained streams are
    /// reported, only the first logical stream is indexed).
    pub extra_serials: Vec<u32>,
}

/// Demux the first logical stream. Corrupt pages (bad CRC) are
/// counted and skipped; a file with no valid Ogg page is Invalid.
pub fn demux_ogg(data: &[u8]) -> DecodeResult<OggDemux> {
    let mut pos = 0usize;
    let mut packets: Vec<OggPacket> = Vec::new();
    let mut partial: Vec<u8> = Vec::new();
    let mut stream = OggStreamInfo::default();
    let mut extra_serials: Vec<u32> = Vec::new();
    let mut expected_seq: Option<u32> = None;
    let mut saw_page = false;
    while pos + 27 <= data.len() {
        if &data[pos..pos + 4] != b"OggS" {
            // Resync to next capture pattern.
            match data[pos + 1..].windows(4).position(|w| w == b"OggS") {
                Some(off) => {
                    pos += 1 + off;
                    continue;
                }
                None => break,
            }
        }
        let version = data[pos + 4];
        let header_type = data[pos + 5];
        let granule = i64::from_le_bytes(data[pos + 6..pos + 14].try_into().unwrap());
        let serial = u32::from_le_bytes(data[pos + 14..pos + 18].try_into().unwrap());
        let seq = u32::from_le_bytes(data[pos + 18..pos + 22].try_into().unwrap());
        let crc_stored = u32::from_le_bytes(data[pos + 22..pos + 26].try_into().unwrap());
        let nseg = data[pos + 26] as usize;
        if pos + 27 + nseg > data.len() {
            break;
        }
        let segments = &data[pos + 27..pos + 27 + nseg];
        let body_len: usize = segments.iter().map(|&s| s as usize).sum();
        let page_len = 27 + nseg + body_len;
        if pos + page_len > data.len() {
            break;
        }
        let page = &data[pos..pos + page_len];
        // CRC over the page with the CRC field zeroed.
        let mut crc_data = page.to_vec();
        crc_data[22..26].fill(0);
        let crc_ok = version == 0 && ogg_crc32(&crc_data) == crc_stored;
        pos += page_len;
        if !saw_page {
            stream.serial = serial;
            saw_page = true;
        }
        if serial != stream.serial {
            if !extra_serials.contains(&serial) {
                extra_serials.push(serial);
            }
            continue;
        }
        stream.pages += 1;
        if !crc_ok {
            stream.crc_errors += 1;
            partial.clear();
            expected_seq = Some(seq.wrapping_add(1));
            continue;
        }
        if let Some(expected) = expected_seq {
            if seq != expected {
                stream.sequence_gaps += 1;
                partial.clear();
            }
        }
        expected_seq = Some(seq.wrapping_add(1));
        if header_type & 0x01 == 0 {
            // Not a continued packet: any partial is orphaned.
            partial.clear();
        }
        if header_type & 0x04 != 0 {
            stream.eos = true;
        }
        if granule >= 0 {
            stream.last_granule = Some(granule);
        }
        let mut body_at = 27 + nseg;
        for (i, &seg) in segments.iter().enumerate() {
            let seg = seg as usize;
            partial.extend_from_slice(&page[body_at..body_at + seg]);
            body_at += seg;
            if seg < 255 {
                let is_last = i + 1 == segments.len();
                packets.push(OggPacket {
                    data: std::mem::take(&mut partial),
                    granule: if is_last && granule >= 0 {
                        Some(granule)
                    } else {
                        None
                    },
                });
            }
        }
    }
    if !saw_page {
        return Err(DecodeError::Invalid("no Ogg pages found".into()));
    }
    stream.packets = packets.len();
    Ok(OggDemux {
        packets,
        stream,
        extra_serials,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OggCodec {
    Vorbis,
    Opus,
    Flac,
    Unknown,
}

impl OggCodec {
    pub fn name(&self) -> &'static str {
        match self {
            OggCodec::Vorbis => "Vorbis",
            OggCodec::Opus => "Opus",
            OggCodec::Flac => "FLAC (Ogg)",
            OggCodec::Unknown => "Ogg (unknown codec)",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VorbisSetupSummary {
    pub codebooks: usize,
    pub floors: usize,
    pub residues: usize,
    pub mappings: usize,
    pub modes: usize,
}

#[derive(Clone, Debug)]
pub struct OggIndex {
    pub codec: OggCodec,
    pub format: AudioFormat,
    pub total_frames: Option<u64>,
    pub tags: Vec<(String, String)>,
    pub vendor: String,
    pub stream: OggStreamInfo,
    pub extra_serials: Vec<u32>,
    /// Vorbis: (bitrate_max, nominal, min) bps; block sizes.
    pub vorbis_bitrates: Option<(i32, i32, i32)>,
    pub vorbis_block_sizes: Option<(u32, u32)>,
    pub vorbis_setup: Option<VorbisSetupSummary>,
    /// Opus: pre-skip samples at 48 kHz, input sample rate.
    pub opus_pre_skip: Option<u16>,
    pub opus_input_rate: Option<u32>,
    /// Audio packets (excluding headers).
    pub audio_packets: usize,
    position: u64,
}

fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn le_i32(b: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn parse_comment(data: &[u8], header_len: usize) -> (String, Vec<(String, String)>) {
    let mut at = header_len;
    let read_str = |data: &[u8], at: &mut usize| -> Option<String> {
        let len = le_u32(data, *at)? as usize;
        *at += 4;
        let bytes = data.get(*at..*at + len)?;
        *at += len;
        Some(String::from_utf8_lossy(bytes).into_owned())
    };
    let vendor = read_str(data, &mut at).unwrap_or_default();
    let count = le_u32(data, at).unwrap_or(0) as usize;
    at += 4;
    let mut tags = Vec::new();
    for _ in 0..count.min(4096) {
        let Some(entry) = read_str(data, &mut at) else {
            break;
        };
        if let Some((k, v)) = entry.split_once('=') {
            tags.push((k.to_ascii_uppercase(), v.to_string()));
        }
    }
    (vendor, tags)
}

/// LSB-first bit reader for the Vorbis setup header.
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}
impl<'a> BitReader<'a> {
    fn read(&mut self, bits: usize) -> Option<u32> {
        let mut value = 0u32;
        for i in 0..bits {
            let byte = *self.data.get(self.pos / 8)?;
            let bit = (byte >> (self.pos % 8)) & 1;
            value |= (bit as u32) << i;
            self.pos += 1;
        }
        Some(value)
    }
}

/// Count setup-header structures. Returns None on any structural
/// inconsistency (the file is then labeled setup-unparsed rather
/// than guessed at). This walks the real Vorbis I setup grammar:
/// codebooks, time placeholders, floors, residues, mappings,
/// modes — enough to validate, not to synthesize.
fn parse_vorbis_setup(data: &[u8], channels: u16) -> Option<VorbisSetupSummary> {
    // data starts after "\x05vorbis".
    let mut r = BitReader { data, pos: 0 };
    let codebooks = r.read(8)? as usize + 1;
    for _ in 0..codebooks {
        if r.read(24)? != 0x5643_42 {
            return None; // "BCV" sync
        }
        let dimensions = r.read(16)?;
        let entries = r.read(24)?;
        if r.read(1)? == 1 {
            // Ordered codeword lengths.
            let mut current = r.read(5)? + 1;
            let mut count = 0u32;
            while count < entries {
                let bits = 32 - (entries - count).leading_zeros();
                count += r.read(bits as usize)?;
                current += 1;
                if current > 32 {
                    return None;
                }
            }
            if count != entries {
                return None;
            }
        } else {
            let sparse = r.read(1)? == 1;
            for _ in 0..entries {
                if !sparse || r.read(1)? == 1 {
                    r.read(5)?;
                }
            }
        }
        let lookup_type = r.read(4)?;
        if lookup_type > 2 {
            return None;
        }
        if lookup_type != 0 {
            r.read(32)?; // minimum value
            r.read(32)?; // delta value
            let value_bits = r.read(4)? + 1;
            let sequence_p = r.read(1)?;
            let _ = sequence_p;
            let values = if lookup_type == 1 {
                // lookup1_values: largest root.
                let mut v = 1u32;
                while v
                    .checked_pow(dimensions.max(1))
                    .map_or(false, |p| p <= entries)
                {
                    v += 1;
                }
                v - 1
            } else {
                entries * dimensions
            };
            for _ in 0..values {
                r.read(value_bits as usize)?;
            }
        }
    }
    let times = r.read(6)? as usize + 1;
    for _ in 0..times {
        if r.read(16)? != 0 {
            return None;
        }
    }
    let floors = r.read(6)? as usize + 1;
    for _ in 0..floors {
        let floor_type = r.read(16)?;
        match floor_type {
            0 => {
                r.read(8)?; // order
                r.read(16)?; // rate
                r.read(16)?; // bark map size
                r.read(6)?; // amplitude bits
                r.read(8)?; // amplitude offset
                let books = r.read(4)? as usize + 1;
                for _ in 0..books {
                    r.read(8)?;
                }
            }
            1 => {
                let partitions = r.read(5)? as usize;
                let mut partition_classes = Vec::new();
                let mut max_class = 0u32;
                for _ in 0..partitions {
                    let class = r.read(4)?;
                    partition_classes.push(class);
                    max_class = max_class.max(class);
                }
                let mut class_dims = Vec::new();
                for _ in 0..=max_class {
                    let dim = r.read(3)? + 1;
                    class_dims.push(dim);
                    let subclasses = r.read(2)?;
                    if subclasses != 0 {
                        r.read(8)?; // masterbooks
                    }
                    for _ in 0..(1usize << subclasses) {
                        r.read(8)?; // subclass book + 1 (0 = unused)
                    }
                }
                r.read(2)?; // multiplier - 1
                let range_bits = r.read(4)?;
                // X[0]=0 and X[1]=1<<range_bits are implicit.
                for &class in &partition_classes {
                    let dim = class_dims[class as usize];
                    for _ in 0..dim {
                        r.read(range_bits as usize)?;
                    }
                }
            }
            _ => return None,
        }
    }
    let residues = r.read(6)? as usize + 1;
    for _ in 0..residues {
        let residue_type = r.read(16)?;
        if residue_type > 2 {
            return None;
        }
        r.read(24)?; // begin
        r.read(24)?; // end
        let partition_size = r.read(24)? + 1;
        let _ = partition_size;
        let classifications = r.read(6)? + 1;
        r.read(8)?; // classbook
        let mut cascade = Vec::new();
        for _ in 0..classifications {
            let low = r.read(3)?;
            let high = if r.read(1)? == 1 { r.read(5)? } else { 0 };
            cascade.push((high << 3) | low);
        }
        for &bits in &cascade {
            for stage in 0..8 {
                if bits & (1 << stage) != 0 {
                    r.read(8)?; // book
                }
            }
        }
    }
    let mappings = r.read(6)? as usize + 1;
    for _ in 0..mappings {
        if r.read(16)? != 0 {
            return None; // only mapping type 0 exists
        }
        let submaps = if r.read(1)? == 1 { r.read(4)? + 1 } else { 1 };
        if r.read(1)? == 1 {
            let coupling_steps = r.read(8)? + 1;
            let channel_bits = {
                let mut v = 1u32;
                let mut bits = 0usize;
                while v < channels as u32 {
                    v <<= 1;
                    bits += 1;
                }
                bits
            };
            for _ in 0..coupling_steps {
                r.read(channel_bits)?;
                r.read(channel_bits)?;
            }
        }
        if r.read(2)? != 0 {
            return None; // reserved
        }
        if submaps > 1 {
            for _ in 0..channels {
                r.read(4)?;
            }
        }
        for _ in 0..submaps {
            r.read(8)?; // time config (discarded)
            r.read(8)?; // floor
            r.read(8)?; // residue
        }
    }
    let modes = r.read(6)? as usize + 1;
    for _ in 0..modes {
        r.read(1)?; // blockflag
        r.read(16)?; // window type
        r.read(16)?; // transform type
        r.read(8)?; // mapping
    }
    if r.read(1)? != 1 {
        return None; // framing bit
    }
    Some(VorbisSetupSummary {
        codebooks,
        floors,
        residues,
        mappings,
        modes,
    })
}

/// Opus TOC byte: mode/bandwidth/frame-duration/stereo + frame
/// count code. Returns (mode name, bandwidth, frame duration in
/// 48 kHz samples, stereo, frame count code).
pub fn parse_opus_toc(toc: u8) -> (&'static str, &'static str, u32, bool, u8) {
    let config = toc >> 3;
    let stereo = toc & 0x04 != 0;
    let code = toc & 0x03;
    // RFC 6716 table 2: config -> mode, bandwidth, frame duration.
    let (mode, bandwidth, dur_ms_x10): (&str, &str, u32) = match config {
        0..=3 => ("SILK", "NB", [100, 200, 400, 600][(config % 4) as usize]),
        4..=7 => ("SILK", "MB", [100, 200, 400, 600][(config % 4) as usize]),
        8..=11 => ("SILK", "WB", [100, 200, 400, 600][(config % 4) as usize]),
        12..=13 => ("Hybrid", "SWB", [100, 200][(config % 2) as usize]),
        14..=15 => ("Hybrid", "FB", [100, 200][(config % 2) as usize]),
        16..=19 => ("CELT", "NB", [25, 50, 100, 200][(config % 4) as usize]),
        20..=23 => ("CELT", "WB", [25, 50, 100, 200][(config % 4) as usize]),
        24..=27 => ("CELT", "SWB", [25, 50, 100, 200][(config % 4) as usize]),
        _ => ("CELT", "FB", [25, 50, 100, 200][(config % 4) as usize]),
    };
    (mode, bandwidth, dur_ms_x10 * 48 / 10, stereo, code)
}

/// Duration of one Opus packet in 48 kHz samples (TOC + frame
/// count code; code 3 reads the frame-count byte).
pub fn opus_packet_samples(packet: &[u8]) -> Option<u32> {
    let toc = *packet.first()?;
    let (_, _, frame_samples, _, code) = parse_opus_toc(toc);
    let frames = match code {
        0 => 1,
        1 | 2 => 2,
        _ => (*packet.get(1)? & 0x3F) as u32,
    };
    if frames == 0 {
        return None;
    }
    Some(frame_samples * frames)
}

impl OggIndex {
    pub fn new(data: Vec<u8>) -> DecodeResult<Self> {
        let demux = demux_ogg(&data)?;
        let first = demux
            .packets
            .first()
            .ok_or_else(|| DecodeError::Invalid("Ogg stream has no packets".into()))?;
        let mut index = OggIndex {
            codec: OggCodec::Unknown,
            format: AudioFormat {
                sample_rate: 0,
                channels: 0,
            },
            total_frames: None,
            tags: Vec::new(),
            vendor: String::new(),
            stream: demux.stream.clone(),
            extra_serials: demux.extra_serials.clone(),
            vorbis_bitrates: None,
            vorbis_block_sizes: None,
            vorbis_setup: None,
            opus_pre_skip: None,
            opus_input_rate: None,
            audio_packets: 0,
            position: 0,
        };
        if first.data.len() >= 30 && &first.data[1..7] == b"vorbis" && first.data[0] == 1 {
            // Vorbis identification header.
            let p = &first.data;
            let channels = p[11] as u16;
            let rate = le_u32(p, 12).unwrap_or(0);
            if channels == 0 || rate == 0 {
                return Err(DecodeError::Invalid(
                    "Vorbis identification header has zero channels/rate".into(),
                ));
            }
            index.codec = OggCodec::Vorbis;
            index.format = AudioFormat {
                sample_rate: rate,
                channels,
            };
            index.vorbis_bitrates = Some((
                le_i32(p, 16).unwrap_or(0),
                le_i32(p, 20).unwrap_or(0),
                le_i32(p, 24).unwrap_or(0),
            ));
            let blocksizes = p[28];
            index.vorbis_block_sizes =
                Some((1u32 << (blocksizes & 0x0F), 1u32 << (blocksizes >> 4)));
            for packet in demux.packets.iter().skip(1).take(2) {
                if packet.data.len() >= 7 && &packet.data[1..7] == b"vorbis" {
                    match packet.data[0] {
                        3 => {
                            let (vendor, tags) = parse_comment(&packet.data, 7);
                            index.vendor = vendor;
                            index.tags = tags;
                        }
                        5 => {
                            index.vorbis_setup = parse_vorbis_setup(&packet.data[7..], channels);
                        }
                        _ => {}
                    }
                }
            }
            index.audio_packets = demux.packets.len().saturating_sub(3);
            index.total_frames = demux
                .stream
                .last_granule
                .filter(|g| *g >= 0)
                .map(|g| g as u64);
        } else if first.data.len() >= 19 && &first.data[0..8] == b"OpusHead" {
            let p = &first.data;
            let channels = p[9] as u16;
            let pre_skip = u16::from_le_bytes(p[10..12].try_into().unwrap());
            let input_rate = le_u32(p, 12).unwrap_or(0);
            index.codec = OggCodec::Opus;
            // Opus always decodes at 48 kHz (RFC 7845).
            index.format = AudioFormat {
                sample_rate: 48_000,
                channels: channels.max(1),
            };
            index.opus_pre_skip = Some(pre_skip);
            index.opus_input_rate = Some(input_rate);
            if let Some(tags_packet) = demux.packets.get(1) {
                if tags_packet.data.len() >= 8 && &tags_packet.data[0..8] == b"OpusTags" {
                    let (vendor, tags) = parse_comment(&tags_packet.data, 8);
                    index.vendor = vendor;
                    index.tags = tags;
                }
            }
            let audio = &demux.packets[2.min(demux.packets.len())..];
            index.audio_packets = audio.len();
            // Granule is authoritative (includes pre-skip); fall
            // back to summing packet durations.
            index.total_frames = match demux.stream.last_granule.filter(|g| *g >= 0) {
                Some(granule) => Some((granule as u64).saturating_sub(pre_skip as u64)),
                None => {
                    let sum: u64 = audio
                        .iter()
                        .filter_map(|p| opus_packet_samples(&p.data))
                        .map(|s| s as u64)
                        .sum();
                    Some(sum.saturating_sub(pre_skip as u64))
                }
            };
        } else if first.data.len() >= 9 && &first.data[0..5] == b"\x7fFLAC" {
            index.codec = OggCodec::Flac;
            index.audio_packets = demux.packets.len().saturating_sub(1);
            // STREAMINFO follows the mapping header; rate/channels
            // live at fixed offsets when present.
            if let Some(info) = demux.packets.get(1) {
                if info.data.len() >= 34 {
                    let rate = ((info.data[10] as u32) << 12)
                        | ((info.data[11] as u32) << 4)
                        | ((info.data[12] as u32) >> 4);
                    let channels = (((info.data[12] >> 1) & 0x07) as u16) + 1;
                    index.format = AudioFormat {
                        sample_rate: rate,
                        channels,
                    };
                }
            }
            index.total_frames = demux
                .stream
                .last_granule
                .filter(|g| *g >= 0)
                .map(|g| g as u64);
        } else {
            index.audio_packets = demux.packets.len();
        }
        Ok(index)
    }

    pub fn synthesis_gap(&self) -> String {
        match self.codec {
            OggCodec::Vorbis => "Vorbis is demuxed/indexed (headers, setup structure, tags, \
                 exact duration) but PCM synthesis (floor/residue/IMDCT) is not implemented yet"
                .into(),
            OggCodec::Opus => "Opus is demuxed/indexed (TOC, tags, exact duration) but PCM \
                 synthesis (SILK/CELT) is not implemented yet"
                .into(),
            OggCodec::Flac => {
                "FLAC-in-Ogg is identified/indexed but not decoded yet (native FLAC decodes)".into()
            }
            OggCodec::Unknown => "Ogg container with an unrecognized codec; no decoder".into(),
        }
    }
}

impl Decoder for OggIndex {
    fn codec_name(&self) -> &'static str {
        self.codec.name()
    }
    fn format(&self) -> AudioFormat {
        self.format
    }
    fn total_frames(&self) -> Option<u64> {
        self.total_frames
    }
    fn position_frames(&self) -> u64 {
        self.position
    }
    fn seek_frame(&mut self, frame: u64) -> DecodeResult<()> {
        self.position = frame.min(self.total_frames.unwrap_or(frame));
        Ok(())
    }
    fn read_frames(&mut self, _out: &mut Vec<f32>, _max: usize) -> DecodeResult<usize> {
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
mod tests {
    use super::*;

    /// Build one Ogg page (correct CRC) carrying `packets`
    /// (each < 255 bytes here) for tests.
    fn page(serial: u32, seq: u32, granule: i64, header_type: u8, packets: &[&[u8]]) -> Vec<u8> {
        let mut segments = Vec::new();
        let mut body = Vec::new();
        for packet in packets {
            let mut remaining = packet.len();
            loop {
                let take = remaining.min(255);
                segments.push(take as u8);
                if take < 255 {
                    break;
                }
                remaining -= 255;
                if remaining == 0 {
                    segments.push(0);
                    break;
                }
            }
            body.extend_from_slice(packet);
        }
        let mut page = Vec::new();
        page.extend_from_slice(b"OggS");
        page.push(0);
        page.push(header_type);
        page.extend_from_slice(&granule.to_le_bytes());
        page.extend_from_slice(&serial.to_le_bytes());
        page.extend_from_slice(&seq.to_le_bytes());
        page.extend_from_slice(&[0; 4]);
        page.push(segments.len() as u8);
        page.extend_from_slice(&segments);
        page.extend_from_slice(&body);
        let crc = ogg_crc32(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        page
    }

    fn vorbis_id() -> Vec<u8> {
        let mut p = vec![1u8];
        p.extend_from_slice(b"vorbis");
        p.extend_from_slice(&0u32.to_le_bytes()); // version
        p.push(2); // channels
        p.extend_from_slice(&44100u32.to_le_bytes());
        p.extend_from_slice(&0i32.to_le_bytes());
        p.extend_from_slice(&128000i32.to_le_bytes());
        p.extend_from_slice(&0i32.to_le_bytes());
        p.push((11 << 4) | 8); // block sizes 256 / 2048
        p.push(1); // framing
        p
    }

    fn vorbis_comment() -> Vec<u8> {
        let mut p = vec![3u8];
        p.extend_from_slice(b"vorbis");
        let vendor = b"test-encoder";
        p.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        p.extend_from_slice(vendor);
        p.extend_from_slice(&1u32.to_le_bytes());
        let tag = b"TITLE=Tone";
        p.extend_from_slice(&(tag.len() as u32).to_le_bytes());
        p.extend_from_slice(tag);
        p.push(1);
        p
    }

    #[test]
    fn vorbis_index_headers_tags_duration_honest_read() {
        let mut data = page(7, 0, 0, 0x02, &[&vorbis_id()]);
        data.extend(page(7, 1, 0, 0, &[&vorbis_comment(), &[5u8; 8]]));
        data.extend(page(7, 2, 11025, 0x04, &[&[0u8; 40], &[0u8; 40]]));
        let mut idx = OggIndex::new(data).unwrap();
        assert_eq!(idx.codec, OggCodec::Vorbis);
        assert_eq!(idx.format.sample_rate, 44100);
        assert_eq!(idx.format.channels, 2);
        assert_eq!(idx.total_frames, Some(11025));
        assert_eq!(idx.tags, vec![("TITLE".into(), "Tone".into())]);
        assert_eq!(idx.vendor, "test-encoder");
        assert_eq!(idx.vorbis_block_sizes, Some((256, 2048)));
        assert_eq!(idx.audio_packets, 2);
        assert!(!idx.decodable());
        let mut out = Vec::new();
        match idx.read_frames(&mut out, 1024) {
            Err(DecodeError::Unsupported(m)) => assert!(m.contains("not implemented"), "{m}"),
            other => panic!("expected Unsupported, got {other:?}"),
        }
        assert!(out.is_empty());
    }

    #[test]
    fn opus_index_toc_duration_preskip() {
        let mut head = b"OpusHead".to_vec();
        head.push(1); // version
        head.push(2); // channels
        head.extend_from_slice(&312u16.to_le_bytes()); // pre-skip
        head.extend_from_slice(&48000u32.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes()); // gain
        head.push(0); // mapping family
        let mut tags = b"OpusTags".to_vec();
        tags.extend_from_slice(&4u32.to_le_bytes());
        tags.extend_from_slice(b"test");
        tags.extend_from_slice(&0u32.to_le_bytes());
        // CELT FB 20ms stereo code 0: config 31 -> toc 31<<3|4.
        let toc = (31u8 << 3) | 0x04;
        assert_eq!(parse_opus_toc(toc), ("CELT", "FB", 960, true, 0));
        assert_eq!(opus_packet_samples(&[toc, 1, 2]), Some(960));
        // Code 3 with 3 frames of 20ms.
        assert_eq!(opus_packet_samples(&[toc | 3, 3, 9]), Some(2880));
        let mut data = page(9, 0, 0, 0x02, &[&head, &tags]);
        // Granule includes pre-skip: 312 + 12000 = 0.25s at 48k.
        data.extend(page(9, 1, 12312, 0x04, &[&[toc, 1], &[toc, 2]]));
        let idx = OggIndex::new(data).unwrap();
        assert_eq!(idx.codec, OggCodec::Opus);
        assert_eq!(idx.format.sample_rate, 48000);
        assert_eq!(idx.total_frames, Some(12000));
        assert_eq!(idx.opus_pre_skip, Some(312));
        assert!((idx.duration_secs().unwrap() - 0.25).abs() < 1e-9);
    }

    #[test]
    fn encoder_fixtures_vorbis_and_opus() {
        // Generated locally with ffmpeg 8.1.2 (validation only,
        // not a runtime/build dependency):
        //   sine 440Hz 0.25s stereo -> libvorbis q3 / libopus 32k
        let vorbis =
            OggIndex::new(include_bytes!("../tests/fixtures/tone-vorbis.ogg").to_vec()).unwrap();
        assert_eq!(vorbis.codec, OggCodec::Vorbis);
        assert_eq!(vorbis.format.sample_rate, 44100);
        assert_eq!(vorbis.format.channels, 2);
        assert_eq!(vorbis.total_frames, Some(11025));
        assert_eq!(vorbis.stream.crc_errors, 0);
        let setup = vorbis
            .vorbis_setup
            .expect("setup header structure parses on a real encoder file");
        assert!(setup.codebooks > 0 && setup.modes > 0, "{setup:?}");
        assert!(vorbis.audio_packets > 0);

        let opus =
            OggIndex::new(include_bytes!("../tests/fixtures/tone-opus.opus").to_vec()).unwrap();
        assert_eq!(opus.codec, OggCodec::Opus);
        assert_eq!(opus.format.sample_rate, 48000);
        assert_eq!(opus.format.channels, 2);
        assert_eq!(opus.total_frames, Some(12000));
        assert_eq!(opus.stream.crc_errors, 0);
        assert!(opus.opus_pre_skip.is_some());
    }

    #[test]
    fn corrupt_crc_counted_and_unknown_codec() {
        let mut data = page(3, 0, 0, 0x02, &[b"NotACodecHeader"]);
        let mut bad = page(3, 1, 100, 0x04, &[&[1u8; 10]]);
        bad[30] ^= 0xFF; // break CRC
        data.extend(bad);
        let idx = OggIndex::new(data).unwrap();
        assert_eq!(idx.codec, OggCodec::Unknown);
        assert_eq!(idx.stream.crc_errors, 1);
        assert!(OggIndex::new(vec![0u8; 64]).is_err());
        assert!(OggIndex::new(Vec::new()).is_err());
    }
}
