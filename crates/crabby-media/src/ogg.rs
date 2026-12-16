//! Ogg container parsing and codec identification, pure Rust.
//!
//! What is real here:
//! - Page parsing with the Ogg CRC-32 (poly 0x04C11DB7, init 0,
//!   non-reflected) verified per page, resync past garbage/corrupt
//!   pages, packet reassembly across pages (255-byte lacing +
//!   continued flag), and multiplexed + chained logical streams.
//! - Codec identification from the first packet: Vorbis, Opus,
//!   FLAC (RFC 5334 mapping), Speex, Theora, Skeleton, or an honest
//!   "unknown" label.
//! - Vorbis/Opus identification headers (channels, rate, Opus
//!   pre-skip), Vorbis-comment / OpusTags metadata, exact duration
//!   from the final granule position, and a granule seek-point map
//!   (frame -> page byte offset) for a future synthesis decoder.
//! - **Ogg FLAC actually decodes**: the RFC 5334 header packets are
//!   reassembled into a native FLAC stream and handed to
//!   [`crate::flac::FlacDecoder`], so `.ogg`/`.oga` files carrying
//!   FLAC produce real PCM with sample-accurate seek.
//!
//! What is not: Vorbis and Opus PCM synthesis (codebooks/floor/
//! residue/MDCT for Vorbis, SILK/CELT for Opus) is not implemented.
//! Those streams are indexed (duration, tags, seek map) and
//! `read_frames` returns an honest `Unsupported`, mirroring MP3.

use crate::decoder::{AudioFormat, DecodeError, DecodeResult, Decoder};
use crate::flac::FlacDecoder;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OggCodec {
    Vorbis,
    Opus,
    Flac,
    /// Recognized non-audio or not-yet-decoded codec, by name.
    Other(String),
}

impl OggCodec {
    pub fn label(&self) -> &str {
        match self {
            OggCodec::Vorbis => "Ogg Vorbis",
            OggCodec::Opus => "Ogg Opus",
            OggCodec::Flac => "Ogg FLAC",
            OggCodec::Other(name) => name,
        }
    }
    pub fn is_audio(&self) -> bool {
        matches!(self, OggCodec::Vorbis | OggCodec::Opus | OggCodec::Flac)
    }
    /// True when PCM synthesis exists for this codec today.
    pub fn decodable(&self) -> bool {
        matches!(self, OggCodec::Flac)
    }
}

/// Facts about one logical Ogg stream (one BOS..EOS chain link).
#[derive(Clone, Debug, PartialEq)]
pub struct OggStreamInfo {
    pub serial: u32,
    pub codec: OggCodec,
    /// Decoded format when the codec header provides one. Opus is
    /// always 48 kHz here (the granule clock), whatever the input
    /// rate in OpusHead was.
    pub format: Option<AudioFormat>,
    /// Total frames at `format.sample_rate`, from the final granule
    /// (Opus: granule minus pre-skip). `None` when no page carried
    /// a granule or, for head probes, EOS was not seen.
    pub total_frames: Option<u64>,
    pub duration_secs: Option<f64>,
    pub vendor: Option<String>,
    /// Vorbis-comment / OpusTags entries, keys as written.
    pub tags: Vec<(String, String)>,
    pub packets: usize,
    pub pages: usize,
    pub eos: bool,
    /// (frame, page byte offset) checkpoints, monotonic in frame.
    pub seek_points: Vec<(u64, u64)>,
}

impl OggStreamInfo {
    /// Case-insensitive Vorbis-comment lookup (`TITLE`, `Artist`, …).
    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OggFile {
    pub streams: Vec<OggStreamInfo>,
    /// Pages dropped for CRC/version failure (resync continued).
    pub bad_pages: usize,
    /// Non-page bytes skipped while resyncing.
    pub skipped_bytes: usize,
}

impl OggFile {
    /// First audio stream (Vorbis/Opus/FLAC), if any.
    pub fn audio_stream(&self) -> Option<&OggStreamInfo> {
        self.streams.iter().find(|s| s.codec.is_audio())
    }
}

/// Ogg CRC-32: polynomial 0x04C11DB7, initial value 0, no input or
/// output reflection, no final XOR (RFC 3533 §6).
pub fn ogg_crc32(data: &[u8]) -> u32 {
    ogg_crc32_update(0, data)
}

fn ogg_crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, entry) in t.iter_mut().enumerate() {
            let mut r = (i as u32) << 24;
            for _ in 0..8 {
                r = if r & 0x8000_0000 != 0 {
                    (r << 1) ^ 0x04C1_1DB7
                } else {
                    r << 1
                };
            }
            *entry = r;
        }
        t
    });
    for &b in data {
        crc = (crc << 8) ^ table[(((crc >> 24) as u8) ^ b) as usize];
    }
    crc
}

struct Packet {
    data: Vec<u8>,
    /// Granule of the page this packet completed on, when this was
    /// the last packet to complete on that page and it was >= 0.
    granule: Option<i64>,
}

struct LogicalStream {
    serial: u32,
    packets: Vec<Packet>,
    pages: usize,
    eos: bool,
    /// (granule, page offset) for pages where a packet completed.
    granule_pages: Vec<(i64, u64)>,
    pending: Vec<u8>,
    /// Discarding the tail of a packet whose head was lost.
    discarding: bool,
}

impl LogicalStream {
    fn new(serial: u32) -> Self {
        Self {
            serial,
            packets: Vec::new(),
            pages: 0,
            eos: false,
            granule_pages: Vec::new(),
            pending: Vec::new(),
            discarding: false,
        }
    }
    fn last_granule(&self) -> Option<i64> {
        self.granule_pages.iter().map(|(g, _)| *g).max()
    }
}

struct ParsedOgg {
    streams: Vec<LogicalStream>,
    bad_pages: usize,
    skipped_bytes: usize,
}

/// Parse pages and reassemble packets. Corrupt pages are dropped
/// and parsing resyncs at the next capture pattern; a truncated
/// final page simply ends parsing. Never panics on bad input.
fn parse_pages(data: &[u8]) -> ParsedOgg {
    let mut streams: Vec<LogicalStream> = Vec::new();
    let mut bad_pages = 0usize;
    let mut skipped_bytes = 0usize;
    let mut pos = 0usize;

    while pos + 27 <= data.len() {
        // Resync to the capture pattern.
        match find_capture(&data[pos..]) {
            Some(0) => {}
            Some(off) => {
                skipped_bytes += off;
                pos += off;
                continue;
            }
            None => {
                skipped_bytes += data.len() - pos;
                break;
            }
        }
        if pos + 27 > data.len() {
            break;
        }
        let header = &data[pos..pos + 27];
        let version = header[4];
        let flags = header[5];
        let granule = i64::from_le_bytes(header[6..14].try_into().unwrap());
        let serial = u32::from_le_bytes(header[14..18].try_into().unwrap());
        let stored_crc = u32::from_le_bytes(header[22..26].try_into().unwrap());
        let n_segments = header[26] as usize;
        if pos + 27 + n_segments > data.len() {
            break; // truncated segment table
        }
        let segments = &data[pos + 27..pos + 27 + n_segments];
        let body_len: usize = segments.iter().map(|&s| s as usize).sum();
        let page_len = 27 + n_segments + body_len;
        if pos + page_len > data.len() {
            break; // truncated final page: keep what we have
        }
        let page = &data[pos..pos + page_len];

        // CRC over the whole page with the CRC field zeroed.
        let crc = ogg_crc32_update(
            ogg_crc32_update(ogg_crc32(&page[..22]), &[0, 0, 0, 0]),
            &page[26..],
        );
        if version != 0 || crc != stored_crc {
            bad_pages += 1;
            pos += 4; // resync after this capture pattern
            continue;
        }

        let continued = flags & 0x01 != 0;
        let bos = flags & 0x02 != 0;
        let eos = flags & 0x04 != 0;

        // Find or start the logical stream for this serial. A BOS
        // after EOS (chained stream, possibly reusing the serial)
        // starts a fresh entry.
        let idx = match streams.iter().rposition(|s| s.serial == serial && !s.eos) {
            Some(i) if !bos => i,
            Some(i) if streams[i].pages == 0 => i,
            _ => {
                streams.push(LogicalStream::new(serial));
                streams.len() - 1
            }
        };
        let stream = &mut streams[idx];
        stream.pages += 1;
        if eos {
            stream.eos = true;
        }
        if continued && stream.pending.is_empty() && !stream.discarding {
            // Head of this packet was on a page we never saw.
            stream.discarding = true;
        }
        if !continued && !stream.pending.is_empty() {
            // Previous packet never completed (lost page): drop it.
            stream.pending.clear();
            stream.discarding = false;
        }

        let mut body_off = pos + 27 + n_segments;
        let mut completed: Vec<usize> = Vec::new(); // packet indexes
        for &seg in segments {
            let seg = seg as usize;
            if !stream.discarding {
                stream
                    .pending
                    .extend_from_slice(&data[body_off..body_off + seg]);
            }
            body_off += seg;
            if seg < 255 {
                if stream.discarding {
                    stream.discarding = false;
                } else {
                    let packet = Packet {
                        data: std::mem::take(&mut stream.pending),
                        granule: None,
                    };
                    stream.packets.push(packet);
                    completed.push(stream.packets.len() - 1);
                }
            }
        }
        if granule >= 0 {
            if let Some(&last) = completed.last() {
                stream.packets[last].granule = Some(granule);
                stream.granule_pages.push((granule, pos as u64));
            }
        }
        pos += page_len;
    }

    ParsedOgg {
        streams,
        bad_pages,
        skipped_bytes,
    }
}

fn find_capture(data: &[u8]) -> Option<usize> {
    data.windows(4).position(|w| w == b"OggS")
}

/// Vorbis-comment body: vendor string + counted `KEY=value` entries
/// (all lengths little-endian u32). `framing` expects the trailing
/// framing byte Vorbis comment headers carry (OpusTags/FLAC do not).
fn parse_comment(data: &[u8], framing: bool) -> Option<(String, Vec<(String, String)>)> {
    let mut pos = 0usize;
    let take_str = |data: &[u8], pos: &mut usize| -> Option<String> {
        let len = u32::from_le_bytes(data.get(*pos..*pos + 4)?.try_into().ok()?) as usize;
        *pos += 4;
        let bytes = data.get(*pos..*pos + len)?;
        *pos += len;
        Some(String::from_utf8_lossy(bytes).into_owned())
    };
    let vendor = take_str(data, &mut pos)?;
    let count = u32::from_le_bytes(data.get(pos..pos + 4)?.try_into().ok()?) as usize;
    pos += 4;
    if count > 100_000 {
        return None;
    }
    let mut tags = Vec::new();
    for _ in 0..count {
        let entry = take_str(data, &mut pos)?;
        if let Some((key, value)) = entry.split_once('=') {
            if !key.is_empty() {
                tags.push((key.to_string(), value.to_string()));
            }
        }
    }
    if framing && data.get(pos).map(|b| b & 1) != Some(1) {
        return None;
    }
    Some((vendor, tags))
}

fn identify(stream: &LogicalStream, complete: bool) -> OggStreamInfo {
    let first: &[u8] = stream
        .packets
        .first()
        .map(|p| p.data.as_slice())
        .unwrap_or(&[]);
    let mut codec = OggCodec::Other("Ogg (unknown codec)".into());
    let mut format = None;
    let mut vendor = None;
    let mut tags = Vec::new();
    // Frames to subtract from granules (Opus pre-skip).
    let mut granule_bias: i64 = 0;
    let mut header_total: Option<u64> = None;

    if first.starts_with(b"\x01vorbis") && first.len() >= 30 {
        codec = OggCodec::Vorbis;
        let channels = first[11] as u16;
        let rate = u32::from_le_bytes(first[12..16].try_into().unwrap());
        if channels > 0 && rate > 0 {
            format = Some(AudioFormat {
                sample_rate: rate,
                channels,
            });
        }
        if let Some(comment) = stream.packets.get(1) {
            if comment.data.starts_with(b"\x03vorbis") {
                if let Some((v, t)) = parse_comment(&comment.data[7..], true) {
                    vendor = Some(v);
                    tags = t;
                }
            }
        }
    } else if first.starts_with(b"OpusHead") && first.len() >= 19 {
        codec = OggCodec::Opus;
        let channels = first[9] as u16;
        granule_bias = u16::from_le_bytes([first[10], first[11]]) as i64;
        if channels > 0 {
            format = Some(AudioFormat {
                sample_rate: 48_000,
                channels,
            });
        }
        if let Some(comment) = stream.packets.get(1) {
            if comment.data.starts_with(b"OpusTags") {
                if let Some((v, t)) = parse_comment(&comment.data[8..], false) {
                    vendor = Some(v);
                    tags = t;
                }
            }
        }
    } else if first.len() >= 9 && first[0] == 0x7F && &first[1..5] == b"FLAC" {
        codec = OggCodec::Flac;
        if let Ok(blocks) = flac_header_blocks(stream) {
            for (block_type, body) in &blocks {
                match block_type {
                    0 if body.len() >= 34 => {
                        let rate = ((body[10] as u32) << 12)
                            | ((body[11] as u32) << 4)
                            | ((body[12] as u32) >> 4);
                        let channels = (((body[12] >> 1) & 0x07) + 1) as u16;
                        let total = (((body[13] & 0x0F) as u64) << 32)
                            | ((body[14] as u64) << 24)
                            | ((body[15] as u64) << 16)
                            | ((body[16] as u64) << 8)
                            | (body[17] as u64);
                        if rate > 0 {
                            format = Some(AudioFormat {
                                sample_rate: rate,
                                channels,
                            });
                        }
                        if total > 0 {
                            header_total = Some(total);
                        }
                    }
                    4 => {
                        if let Some((v, t)) = parse_comment(body, false) {
                            vendor = Some(v);
                            tags = t;
                        }
                    }
                    _ => {}
                }
            }
        }
    } else if first.starts_with(b"Speex   ") {
        codec = OggCodec::Other("Ogg Speex".into());
    } else if first.starts_with(b"\x80theora") {
        codec = OggCodec::Other("Ogg Theora".into());
    } else if first.starts_with(b"fishead\0") {
        codec = OggCodec::Other("Ogg Skeleton".into());
    }

    // Duration: header total (FLAC STREAMINFO) wins; otherwise the
    // final granule, but only when the data is the whole file or
    // EOS was seen — a head probe of a long file must not report
    // the granule it happened to reach as the track length.
    let granule_total = stream
        .last_granule()
        .map(|g| (g - granule_bias).max(0) as u64);
    let total_frames = header_total.or(if complete || stream.eos {
        granule_total
    } else {
        None
    });
    let duration_secs = match (format, total_frames) {
        (Some(f), Some(frames)) if f.sample_rate > 0 => Some(frames as f64 / f.sample_rate as f64),
        _ => None,
    };
    let mut seek_points: Vec<(u64, u64)> = Vec::new();
    for &(granule, offset) in &stream.granule_pages {
        let frame = (granule - granule_bias).max(0) as u64;
        if seek_points.last().map(|(f, _)| frame > *f).unwrap_or(true) {
            seek_points.push((frame, offset));
        }
    }

    OggStreamInfo {
        serial: stream.serial,
        codec,
        format,
        total_frames,
        duration_secs,
        vendor,
        tags,
        packets: stream.packets.len(),
        pages: stream.pages,
        eos: stream.eos,
        seek_points,
    }
}

/// RFC 5334 header packets -> native FLAC metadata blocks
/// (type, body), plus the index of the first audio packet.
/// The first packet is `\x7F FLAC major minor header-count(2 BE)`
/// followed by `fLaC` and the STREAMINFO block; each remaining
/// metadata block occupies its own packet. The header-count field
/// is recorded by encoders with either convention (including or
/// excluding the first packet), so block structure — the
/// last-metadata-block flag — decides, not the count.
fn flac_header_blocks(stream: &LogicalStream) -> DecodeResult<Vec<(u8, Vec<u8>)>> {
    let (blocks, _) = flac_split(stream)?;
    Ok(blocks)
}

fn flac_split(stream: &LogicalStream) -> DecodeResult<(Vec<(u8, Vec<u8>)>, usize)> {
    let first = &stream
        .packets
        .first()
        .ok_or_else(|| DecodeError::Invalid("Ogg FLAC stream has no packets".into()))?
        .data;
    if first.len() < 9 || first[0] != 0x7F || &first[1..5] != b"FLAC" {
        return Err(DecodeError::Invalid("not an Ogg FLAC stream".into()));
    }
    if first[5] != 1 {
        return Err(DecodeError::Unsupported(format!(
            "Ogg FLAC mapping version {}.{} (only 1.x is supported)",
            first[5], first[6]
        )));
    }
    if first.get(9..13) != Some(b"fLaC".as_slice()) {
        return Err(DecodeError::Invalid(
            "Ogg FLAC first packet lacks the fLaC signature".into(),
        ));
    }
    let mut blocks: Vec<(u8, Vec<u8>)> = Vec::new();
    let mut last_seen = false;
    // Blocks packed into the first packet after the signature
    // (spec: STREAMINFO only, but tolerate more).
    let mut pos = 13usize;
    while pos + 4 <= first.len() && !last_seen {
        let header = first[pos];
        let len = ((first[pos + 1] as usize) << 16)
            | ((first[pos + 2] as usize) << 8)
            | (first[pos + 3] as usize);
        let body = first
            .get(pos + 4..pos + 4 + len)
            .ok_or_else(|| DecodeError::Invalid("Ogg FLAC header block truncated".into()))?;
        blocks.push((header & 0x7F, body.to_vec()));
        last_seen = header & 0x80 != 0;
        pos += 4 + len;
    }
    if blocks.is_empty() || blocks[0].0 != 0 {
        return Err(DecodeError::Invalid(
            "Ogg FLAC first header block is not STREAMINFO".into(),
        ));
    }
    let mut next = 1usize;
    while !last_seen && next < stream.packets.len() {
        let packet = &stream.packets[next].data;
        // A FLAC frame sync here means the encoder never set the
        // last-block flag; treat the rest as audio.
        if packet.len() >= 2 && packet[0] == 0xFF && (packet[1] & 0xFE) == 0xF8 {
            break;
        }
        if packet.len() < 4 {
            return Err(DecodeError::Invalid(
                "Ogg FLAC header packet too small".into(),
            ));
        }
        let header = packet[0];
        let len = ((packet[1] as usize) << 16) | ((packet[2] as usize) << 8) | (packet[3] as usize);
        if len + 4 != packet.len() {
            return Err(DecodeError::Invalid(
                "Ogg FLAC header packet length mismatch".into(),
            ));
        }
        blocks.push((header & 0x7F, packet[4..].to_vec()));
        last_seen = header & 0x80 != 0;
        next += 1;
    }
    Ok((blocks, next))
}

/// Parse a complete Ogg file image into stream facts.
pub fn parse_ogg(data: &[u8]) -> DecodeResult<OggFile> {
    if !data.starts_with(b"OggS") {
        return Err(DecodeError::Invalid("not an Ogg file".into()));
    }
    let parsed = parse_pages(data);
    if parsed.streams.is_empty() {
        return Err(DecodeError::Invalid(
            "Ogg file contains no valid pages".into(),
        ));
    }
    Ok(OggFile {
        streams: parsed.streams.iter().map(|s| identify(s, true)).collect(),
        bad_pages: parsed.bad_pages,
        skipped_bytes: parsed.skipped_bytes,
    })
}

/// Probe the first audio stream from leading bytes (tags always;
/// duration only when EOS is inside the window). `None` when the
/// bytes are not Ogg or carry no audio stream.
pub fn probe_ogg_head(data: &[u8]) -> Option<OggStreamInfo> {
    if !data.starts_with(b"OggS") {
        return None;
    }
    let parsed = parse_pages(data);
    parsed
        .streams
        .iter()
        .map(|s| identify(s, false))
        .find(|s| s.codec.is_audio())
}

/// Decoder for an Ogg file image. Ogg FLAC decodes for real via
/// the native FLAC decoder; Vorbis/Opus are indexed only.
pub struct OggDecoder {
    info: OggStreamInfo,
    streams: Vec<OggStreamInfo>,
    inner: Option<FlacDecoder>,
    position: u64,
}

impl OggDecoder {
    pub fn new(data: Vec<u8>) -> DecodeResult<Self> {
        if !data.starts_with(b"OggS") {
            return Err(DecodeError::Invalid("not an Ogg file".into()));
        }
        let parsed = parse_pages(&data);
        let streams: Vec<OggStreamInfo> =
            parsed.streams.iter().map(|s| identify(s, true)).collect();
        let audio_idx = streams
            .iter()
            .position(|s| s.codec.is_audio())
            .ok_or_else(|| {
                let names: Vec<&str> = streams.iter().map(|s| s.codec.label()).collect();
                DecodeError::Unsupported(format!(
                    "Ogg file has no Vorbis/Opus/FLAC audio stream (found: {})",
                    if names.is_empty() {
                        "no valid pages".to_string()
                    } else {
                        names.join(", ")
                    }
                ))
            })?;
        let info = streams[audio_idx].clone();
        let inner = if info.codec == OggCodec::Flac {
            let logical = &parsed.streams[audio_idx];
            let (blocks, first_audio) = flac_split(logical)?;
            // Reassemble the native FLAC stream: signature, metadata
            // blocks (last-block flag only on the final one), then
            // the audio packets, each of which is one FLAC frame.
            let mut native = b"fLaC".to_vec();
            let last = blocks.len() - 1;
            for (i, (block_type, body)) in blocks.iter().enumerate() {
                native.push(if i == last {
                    0x80 | block_type
                } else {
                    *block_type
                });
                let len = body.len();
                native.extend_from_slice(&[(len >> 16) as u8, (len >> 8) as u8, len as u8]);
                native.extend_from_slice(body);
            }
            for packet in &logical.packets[first_audio..] {
                native.extend_from_slice(&packet.data);
            }
            Some(FlacDecoder::new(native)?)
        } else {
            None
        };
        Ok(Self {
            info,
            streams,
            inner,
            position: 0,
        })
    }

    pub fn info(&self) -> &OggStreamInfo {
        &self.info
    }
    pub fn streams(&self) -> &[OggStreamInfo] {
        &self.streams
    }
}

impl Decoder for OggDecoder {
    fn codec_name(&self) -> &'static str {
        match self.info.codec {
            OggCodec::Vorbis => "Ogg Vorbis",
            OggCodec::Opus => "Ogg Opus",
            OggCodec::Flac => "Ogg FLAC",
            OggCodec::Other(_) => "Ogg",
        }
    }
    fn format(&self) -> AudioFormat {
        if let Some(inner) = &self.inner {
            return inner.format();
        }
        self.info.format.unwrap_or(AudioFormat {
            sample_rate: 0,
            channels: 0,
        })
    }
    fn total_frames(&self) -> Option<u64> {
        // STREAMINFO total via the inner decoder when it has one;
        // otherwise the Ogg granule total.
        self.inner
            .as_ref()
            .and_then(|d| d.total_frames())
            .or(self.info.total_frames)
    }
    fn position_frames(&self) -> u64 {
        match &self.inner {
            Some(inner) => inner.position_frames(),
            None => self.position,
        }
    }
    fn seek_frame(&mut self, frame: u64) -> DecodeResult<()> {
        match &mut self.inner {
            Some(inner) => inner.seek_frame(frame),
            None => {
                // The granule seek map is exact even though
                // synthesis is missing.
                self.position = match self.info.total_frames {
                    Some(total) => frame.min(total),
                    None => frame,
                };
                Ok(())
            }
        }
    }
    fn read_frames(&mut self, out: &mut Vec<f32>, max_frames: usize) -> DecodeResult<usize> {
        match &mut self.inner {
            Some(inner) => inner.read_frames(out, max_frames),
            None => Err(DecodeError::Unsupported(format!(
                "{} is indexed (duration/tags/seek map) but PCM synthesis is not implemented yet",
                self.codec_name()
            ))),
        }
    }
    fn decodable(&self) -> bool {
        self.inner.is_some()
    }
}

#[cfg(test)]
pub(crate) mod test_fixtures {
    use super::ogg_crc32;

    pub const BOS: u8 = 0x02;
    pub const EOS: u8 = 0x04;
    pub const CONTINUED: u8 = 0x01;

    pub fn last_capture(data: &[u8]) -> usize {
        data.windows(4).rposition(|w| w == b"OggS").unwrap()
    }

    /// One Ogg page from raw segment payloads (each <= 255 bytes).
    pub fn page(serial: u32, seq: u32, flags: u8, granule: i64, segments: &[&[u8]]) -> Vec<u8> {
        let mut out = b"OggS".to_vec();
        out.push(0); // version
        out.push(flags);
        out.extend_from_slice(&granule.to_le_bytes());
        out.extend_from_slice(&serial.to_le_bytes());
        out.extend_from_slice(&seq.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]); // CRC placeholder
        out.push(segments.len() as u8);
        for seg in segments {
            assert!(seg.len() <= 255);
            out.push(seg.len() as u8);
        }
        for seg in segments {
            out.extend_from_slice(seg);
        }
        let crc = ogg_crc32(&out);
        out[22..26].copy_from_slice(&crc.to_le_bytes());
        out
    }

    /// Page carrying whole packets (lacing applied per packet).
    pub fn packet_page(
        serial: u32,
        seq: u32,
        flags: u8,
        granule: i64,
        packets: &[&[u8]],
    ) -> Vec<u8> {
        let mut segments: Vec<&[u8]> = Vec::new();
        for packet in packets {
            let mut rest = *packet;
            loop {
                let take = rest.len().min(255);
                segments.push(&rest[..take]);
                rest = &rest[take..];
                if take < 255 {
                    break;
                }
                if rest.is_empty() {
                    segments.push(&[]);
                    break;
                }
            }
        }
        page(serial, seq, flags, granule, &segments)
    }

    pub fn comment_body(vendor: &str, tags: &[(&str, &str)], framing: bool) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        out.extend_from_slice(vendor.as_bytes());
        out.extend_from_slice(&(tags.len() as u32).to_le_bytes());
        for (k, v) in tags {
            let entry = format!("{k}={v}");
            out.extend_from_slice(&(entry.len() as u32).to_le_bytes());
            out.extend_from_slice(entry.as_bytes());
        }
        if framing {
            out.push(1);
        }
        out
    }

    pub fn vorbis_id(channels: u8, rate: u32) -> Vec<u8> {
        let mut p = b"\x01vorbis".to_vec();
        p.extend_from_slice(&0u32.to_le_bytes()); // version
        p.push(channels);
        p.extend_from_slice(&rate.to_le_bytes());
        p.extend_from_slice(&0i32.to_le_bytes()); // bitrate max
        p.extend_from_slice(&128_000i32.to_le_bytes()); // nominal
        p.extend_from_slice(&0i32.to_le_bytes()); // min
        p.push(0xB8); // blocksizes
        p.push(1); // framing
        p
    }

    pub fn vorbis_file() -> Vec<u8> {
        let id = vorbis_id(2, 44_100);
        let mut comment = b"\x03vorbis".to_vec();
        comment.extend(comment_body(
            "crabby-test",
            &[
                ("TITLE", "Test Song"),
                ("ARTIST", "Tester"),
                ("TRACKNUMBER", "3/9"),
            ],
            true,
        ));
        let setup = b"\x05vorbis-setup-bytes".to_vec();
        let mut out = packet_page(7, 0, BOS, 0, &[&id]);
        out.extend(packet_page(7, 1, 0, 0, &[&comment, &setup]));
        out.extend(packet_page(7, 2, 0, 44_100, &[&[0xAA; 40]]));
        out.extend(packet_page(7, 3, EOS, 88_200, &[&[0xBB; 30]]));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::*;
    use super::*;
    use crate::flac::test_fixtures as flac_fixtures;

    #[test]
    fn crc_matches_bitwise_reference() {
        // Independent bit-at-a-time implementation of RFC 3533 CRC.
        fn reference(data: &[u8]) -> u32 {
            let mut crc = 0u32;
            for &b in data {
                crc ^= (b as u32) << 24;
                for _ in 0..8 {
                    crc = if crc & 0x8000_0000 != 0 {
                        (crc << 1) ^ 0x04C1_1DB7
                    } else {
                        crc << 1
                    };
                }
            }
            crc
        }
        assert_eq!(ogg_crc32(b""), 0);
        for sample in [&b"OggS"[..], b"123456789", &[0xFF; 300]] {
            assert_eq!(ogg_crc32(sample), reference(sample));
        }
    }

    #[test]
    fn vorbis_indexed_with_tags_duration_and_seek_map() {
        let data = vorbis_file();
        let file = parse_ogg(&data).unwrap();
        assert_eq!(file.bad_pages, 0);
        let info = file.audio_stream().unwrap();
        assert_eq!(info.codec, OggCodec::Vorbis);
        assert_eq!(
            info.format,
            Some(AudioFormat {
                sample_rate: 44_100,
                channels: 2
            })
        );
        assert_eq!(info.total_frames, Some(88_200));
        assert_eq!(info.duration_secs, Some(2.0));
        assert_eq!(info.vendor.as_deref(), Some("crabby-test"));
        assert_eq!(info.tag("title"), Some("Test Song"));
        assert_eq!(info.tag("ARTIST"), Some("Tester"));
        assert!(info.eos);
        // Seek checkpoints at each granule-bearing page.
        let frames: Vec<u64> = info.seek_points.iter().map(|(f, _)| *f).collect();
        assert_eq!(frames, vec![0, 44_100, 88_200]);

        let mut dec = OggDecoder::new(data).unwrap();
        assert_eq!(dec.codec_name(), "Ogg Vorbis");
        assert!(!dec.decodable());
        assert_eq!(dec.total_frames(), Some(88_200));
        dec.seek_frame(999_999).unwrap();
        assert_eq!(dec.position_frames(), 88_200);
        let mut out = Vec::new();
        match dec.read_frames(&mut out, 16) {
            Err(DecodeError::Unsupported(msg)) => {
                assert!(msg.contains("not implemented"), "{msg}")
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn opus_duration_subtracts_preskip() {
        let mut head = b"OpusHead".to_vec();
        head.push(1); // version
        head.push(2); // channels
        head.extend_from_slice(&312u16.to_le_bytes()); // pre-skip
        head.extend_from_slice(&44_100u32.to_le_bytes()); // input rate
        head.extend_from_slice(&0i16.to_le_bytes()); // gain
        head.push(0); // mapping family
        let mut tags = b"OpusTags".to_vec();
        tags.extend(comment_body(
            "crabby-test",
            &[("TITLE", "Opus Song")],
            false,
        ));
        let mut data = packet_page(9, 0, BOS, 0, &[&head]);
        data.extend(packet_page(9, 1, 0, 0, &[&tags]));
        // Final granule includes the 312 pre-skip samples.
        data.extend(packet_page(9, 2, EOS, 48_312, &[&[0x00; 20]]));

        let file = parse_ogg(&data).unwrap();
        let info = file.audio_stream().unwrap();
        assert_eq!(info.codec, OggCodec::Opus);
        assert_eq!(info.format.unwrap().sample_rate, 48_000);
        assert_eq!(info.total_frames, Some(48_000));
        assert_eq!(info.duration_secs, Some(1.0));
        assert_eq!(info.tag("TITLE"), Some("Opus Song"));
    }

    /// Ogg FLAC: STREAMINFO + comment header packets, then two
    /// verbatim stereo frames; granules track cumulative samples.
    fn ogg_flac_file() -> (Vec<u8>, Vec<i64>, Vec<i64>) {
        let left: Vec<i64> = (0..16).map(|i| i * 1000 - 8000).collect();
        let right: Vec<i64> = (0..16).map(|i| 8000 - i * 500).collect();
        // Native header with last-block flag cleared: a comment
        // block follows in its own packet.
        let mut native_head = flac_fixtures::streaminfo(44_100, 2, 16, 32, &[]);
        native_head[4] = 0x00;
        let mut first = vec![0x7F];
        first.extend_from_slice(b"FLAC");
        first.push(1); // major
        first.push(0); // minor
        first.extend_from_slice(&2u16.to_be_bytes()); // header packets
        first.extend_from_slice(&native_head);

        let comment = comment_body("crabby-test", &[("TITLE", "Flac Song")], false);
        let mut comment_packet = vec![0x80 | 4];
        comment_packet.extend_from_slice(&[
            (comment.len() >> 16) as u8,
            (comment.len() >> 8) as u8,
            comment.len() as u8,
        ]);
        comment_packet.extend_from_slice(&comment);

        let frame1 = flac_fixtures::frame(16, 1, 0, |bw| {
            for samples in [&left, &right] {
                bw.bits(0, 1);
                bw.bits(0b000001, 6); // verbatim
                bw.bits(0, 1);
                for s in samples {
                    bw.signed(*s, 16);
                }
            }
        });
        let frame2 = flac_fixtures::frame(16, 1, 16, |bw| {
            for v in [16384i64, -16384] {
                bw.bits(0, 1);
                bw.bits(0b000000, 6); // constant
                bw.bits(0, 1);
                bw.signed(v, 16);
            }
        });

        let mut data = packet_page(3, 0, BOS, 0, &[&first]);
        data.extend(packet_page(3, 1, 0, 0, &[&comment_packet]));
        data.extend(packet_page(3, 2, 0, 16, &[&frame1]));
        data.extend(packet_page(3, 3, EOS, 32, &[&frame2]));
        (data, left, right)
    }

    #[test]
    fn ogg_flac_decodes_real_pcm_and_seeks() {
        let (data, left, right) = ogg_flac_file();
        let file = parse_ogg(&data).unwrap();
        let info = file.audio_stream().unwrap();
        assert_eq!(info.codec, OggCodec::Flac);
        assert!(info.codec.decodable());
        assert_eq!(info.tag("TITLE"), Some("Flac Song"));
        assert_eq!(info.total_frames, Some(32));

        let mut dec = OggDecoder::new(data).unwrap();
        assert_eq!(dec.codec_name(), "Ogg FLAC");
        assert!(dec.decodable());
        assert_eq!(dec.format().sample_rate, 44_100);
        let mut out = Vec::new();
        loop {
            let n = dec.read_frames(&mut out, 7).unwrap();
            if n == 0 {
                break;
            }
        }
        assert_eq!(out.len(), 64);
        for i in 0..16 {
            assert_eq!(out[i * 2], left[i] as f32 / 32768.0);
            assert_eq!(out[i * 2 + 1], right[i] as f32 / 32768.0);
            assert_eq!(out[32 + i * 2], 0.5);
            assert_eq!(out[32 + i * 2 + 1], -0.5);
        }
        dec.seek_frame(16).unwrap();
        let mut tail = Vec::new();
        assert_eq!(dec.read_frames(&mut tail, 4).unwrap(), 4);
        assert_eq!(tail, vec![0.5, -0.5, 0.5, -0.5, 0.5, -0.5, 0.5, -0.5]);
    }

    #[test]
    fn packet_spanning_pages_reassembles() {
        // A 600-byte comment packet split across two pages: the
        // first page ends mid-packet (255 lacing), the second is
        // flagged continued.
        let id = vorbis_id(1, 22_050);
        let long_title = "x".repeat(560);
        let mut comment = b"\x03vorbis".to_vec();
        comment.extend(comment_body("v", &[("TITLE", &long_title)], true));
        assert!(comment.len() > 510);
        let mut data = packet_page(5, 0, BOS, 0, &[&id]);
        data.extend(page(5, 1, 0, -1, &[&comment[..255], &comment[255..510]]));
        data.extend(packet_page(5, 2, EOS, 22_050, &[&comment[510..]]));
        // Note: packet_page laces the tail as its own packet shape;
        // reassembly only cares that segments continue the packet.
        // The tail page needs the continued flag, so rebuild it:
        let tail_start = data.len() - packet_page(5, 2, EOS, 22_050, &[&comment[510..]]).len();
        data.truncate(tail_start);
        data.extend(page(5, 2, CONTINUED | EOS, 22_050, &[&comment[510..]]));

        let info = parse_ogg(&data).unwrap().audio_stream().unwrap().clone();
        assert_eq!(info.tag("TITLE"), Some(long_title.as_str()));
        assert_eq!(info.total_frames, Some(22_050));
    }

    #[test]
    fn multiplexed_and_chained_streams() {
        // Theora (serial 1) multiplexed with Vorbis (serial 2).
        let theora = b"\x80theora-video-head".to_vec();
        let id = vorbis_id(2, 48_000);
        let mut data = packet_page(1, 0, BOS, 0, &[&theora]);
        data.extend(packet_page(2, 0, BOS, 0, &[&id]));
        data.extend(packet_page(1, 1, EOS, 30, &[&[1u8; 10]]));
        data.extend(packet_page(2, 1, EOS, 48_000, &[&[2u8; 10]]));
        // Chained: a second Vorbis stream after EOS, serial reused.
        data.extend(packet_page(2, 0, BOS, 0, &[&id]));
        data.extend(packet_page(2, 1, EOS, 24_000, &[&[3u8; 10]]));

        let file = parse_ogg(&data).unwrap();
        assert_eq!(file.streams.len(), 3);
        assert_eq!(file.streams[0].codec, OggCodec::Other("Ogg Theora".into()));
        let audio = file.audio_stream().unwrap();
        assert_eq!(audio.serial, 2);
        assert_eq!(audio.total_frames, Some(48_000));
        assert_eq!(file.streams[2].total_frames, Some(24_000));
    }

    #[test]
    fn corrupt_page_and_garbage_resync() {
        let good = vorbis_file();
        // Corrupt one audio page's payload (CRC now wrong) and put
        // garbage before the stream; headers/tags must survive.
        let mut data = b"garbage!".to_vec();
        data.extend_from_slice(&good);
        let last_page = last_capture(&data);
        let payload = last_page + 27 + 1;
        data[payload] ^= 0xFF;
        // parse_ogg requires the capture pattern up front; the
        // decoder path does too, so test resync on a sliced image
        // starting at the first page.
        let sliced = &data[8..];
        let file = parse_ogg(sliced).unwrap();
        assert_eq!(file.bad_pages, 1);
        let info = file.audio_stream().unwrap();
        assert_eq!(info.tag("TITLE"), Some("Test Song"));
        // Final page dropped: duration falls back to the previous
        // granule rather than failing.
        assert_eq!(info.total_frames, Some(44_100));
    }

    #[test]
    fn head_probe_gates_duration_on_eos() {
        let full = vorbis_file();
        // Everything except the final EOS page.
        let head = &full[..last_capture(&full)];
        let info = probe_ogg_head(head).unwrap();
        assert_eq!(info.tag("TITLE"), Some("Test Song"));
        assert_eq!(info.total_frames, None);
        assert_eq!(info.duration_secs, None);
        let info = probe_ogg_head(&full).unwrap();
        assert_eq!(info.total_frames, Some(88_200));
        assert!(probe_ogg_head(b"not ogg at all").is_none());
    }

    #[test]
    fn unknown_and_non_audio_streams_are_honest() {
        let skeleton = b"fishead\0skeleton-head".to_vec();
        let data = packet_page(1, 0, BOS | EOS, 0, &[&skeleton]);
        let file = parse_ogg(&data).unwrap();
        assert_eq!(file.streams[0].codec.label(), "Ogg Skeleton");
        assert!(file.audio_stream().is_none());
        match OggDecoder::new(data) {
            Err(DecodeError::Unsupported(msg)) => {
                assert!(msg.contains("Skeleton"), "{msg}")
            }
            Err(e) => panic!("expected Unsupported, got {e}"),
            Ok(_) => panic!("expected Unsupported, got a decoder"),
        }
        assert!(parse_ogg(b"RIFF....WAVE").is_err());
        // Truncated final page: earlier pages still parse.
        let mut truncated = vorbis_file();
        truncated.truncate(truncated.len() - 5);
        let info = parse_ogg(&truncated)
            .unwrap()
            .audio_stream()
            .unwrap()
            .clone();
        assert_eq!(info.total_frames, Some(44_100));
    }
}
