//! Matroska/WebM (EBML) container probe, pure Rust.
//!
//! What is real here: a defensive EBML walk of the metadata
//! level of a Matroska (`.mkv`/`.mka`/`.mks`) or WebM (`.webm`)
//! file — the EBML header (`DocType` must be `matroska` or
//! `webm`), the Segment, an optional SeekHead (followed for
//! Info/Tracks/Chapters the linear scan did not reach), Info
//! (`TimestampScale`, `Duration`, `Title`, `MuxingApp`,
//! `WritingApp`), Tracks (per-track number/type/`CodecID`/
//! language/name/default/forced/hearing-impaired flags, video
//! pixel dimensions, audio sampling rate/channels/bit depth),
//! Chapters (count, titles, start times), and the first
//! Cluster's `Timestamp` when present.
//!
//! What is not: cluster payloads are not demuxed into frames
//! or samples, and no codec inside the container is decoded.
//! [`crate::video`] reports Matroska/WebM files as demuxed at
//! probe level only, with frame decoding honestly unclaimed.
//!
//! Robustness rules, same spirit as the rest of the crate:
//! every read is bounds-checked, element sizes are capped,
//! unknown-size elements are accepted only where the Matroska
//! spec allows them (Segment and Cluster), a Segment/Cluster
//! that extends past the buffer is clamped (so a head-window
//! probe of a large file still yields its metadata, which
//! writers place before the first Cluster), and malformed
//! input returns an error — never a panic, never a giant
//! allocation. Metadata elements (Info/Tracks/Chapters/
//! SeekHead) that claim bytes past the buffer are an error,
//! not silently half-parsed.

use std::fmt;

/// EBML magic: the ID of the EBML header element.
pub const EBML_MAGIC: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];

/// Hard caps so a corrupt header cannot force unbounded work.
const MAX_HEADER_BYTES: u64 = 1024 * 1024;
const MAX_STRING_BYTES: u64 = 64 * 1024;
const MAX_TRACKS: usize = 1024;
const MAX_CHAPTERS: usize = 10_000;
const MAX_SEEK_ENTRIES: usize = 64;
const MAX_ELEMENTS: usize = 100_000;
const MAX_CHAPTER_DEPTH: usize = 4;
/// Children scanned inside the first Cluster while looking for
/// its Timestamp (writers put it first; blocks end the search).
const MAX_CLUSTER_SCAN: usize = 128;

// Element IDs (marker bits kept, as stored in the file).
mod id {
    pub const EBML: u32 = 0x1A45_DFA3;
    pub const DOC_TYPE: u32 = 0x4282;
    pub const DOC_TYPE_VERSION: u32 = 0x4287;
    pub const DOC_TYPE_READ_VERSION: u32 = 0x4285;
    pub const SEGMENT: u32 = 0x1853_8067;
    pub const SEEK_HEAD: u32 = 0x114D_9B74;
    pub const SEEK: u32 = 0x4DBB;
    pub const SEEK_ID: u32 = 0x53AB;
    pub const SEEK_POSITION: u32 = 0x53AC;
    pub const INFO: u32 = 0x1549_A966;
    pub const TIMESTAMP_SCALE: u32 = 0x2AD7_B1;
    pub const DURATION: u32 = 0x4489;
    pub const TITLE: u32 = 0x7BA9;
    pub const MUXING_APP: u32 = 0x4D80;
    pub const WRITING_APP: u32 = 0x5741;
    pub const TRACKS: u32 = 0x1654_AE6B;
    pub const TRACK_ENTRY: u32 = 0xAE;
    pub const TRACK_NUMBER: u32 = 0xD7;
    pub const TRACK_UID: u32 = 0x73C5;
    pub const TRACK_TYPE: u32 = 0x83;
    pub const FLAG_ENABLED: u32 = 0xB9;
    pub const FLAG_DEFAULT: u32 = 0x88;
    pub const FLAG_FORCED: u32 = 0x55AA;
    pub const FLAG_HEARING_IMPAIRED: u32 = 0x55AB;
    pub const NAME: u32 = 0x536E;
    pub const LANGUAGE: u32 = 0x22B5_9C;
    pub const LANGUAGE_BCP47: u32 = 0x22B5_9D;
    pub const CODEC_ID: u32 = 0x86;
    pub const CODEC_NAME: u32 = 0x2586_88;
    pub const DEFAULT_DURATION: u32 = 0x23E3_83;
    pub const VIDEO: u32 = 0xE0;
    pub const PIXEL_WIDTH: u32 = 0xB0;
    pub const PIXEL_HEIGHT: u32 = 0xBA;
    pub const DISPLAY_WIDTH: u32 = 0x54B0;
    pub const DISPLAY_HEIGHT: u32 = 0x54BA;
    pub const AUDIO: u32 = 0xE1;
    pub const SAMPLING_FREQUENCY: u32 = 0xB5;
    pub const CHANNELS: u32 = 0x9F;
    pub const BIT_DEPTH: u32 = 0x6264;
    pub const CHAPTERS: u32 = 0x1043_A770;
    pub const EDITION_ENTRY: u32 = 0x45B9;
    pub const CHAPTER_ATOM: u32 = 0xB6;
    pub const CHAPTER_TIME_START: u32 = 0x91;
    pub const CHAPTER_DISPLAY: u32 = 0x80;
    pub const CHAP_STRING: u32 = 0x85;
    pub const CLUSTER: u32 = 0x1F43_B675;
    pub const CLUSTER_TIMESTAMP: u32 = 0xE7;
    pub const SIMPLE_BLOCK: u32 = 0xA3;
    pub const BLOCK_GROUP: u32 = 0xA0;
    pub const VOID: u32 = 0xEC;
    pub const CRC32: u32 = 0xBF;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatroskaError {
    /// Corrupt/truncated input.
    Invalid(String),
    /// Recognized EBML, but not a Matroska/WebM document.
    Unsupported(String),
}

impl fmt::Display for MatroskaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MatroskaError::Invalid(m) => write!(f, "invalid Matroska/WebM: {m}"),
            MatroskaError::Unsupported(m) => write!(f, "unsupported: {m}"),
        }
    }
}
impl std::error::Error for MatroskaError {}

type Result<T> = std::result::Result<T, MatroskaError>;

fn invalid<T>(msg: impl Into<String>) -> Result<T> {
    Err(MatroskaError::Invalid(msg.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocType {
    Matroska,
    WebM,
}

impl DocType {
    pub fn label(self) -> &'static str {
        match self {
            DocType::Matroska => "Matroska",
            DocType::WebM => "WebM",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
    Complex,
    Logo,
    Buttons,
    Control,
    Other(u64),
}

impl TrackKind {
    fn from_raw(raw: u64) -> Self {
        match raw {
            1 => TrackKind::Video,
            2 => TrackKind::Audio,
            17 => TrackKind::Subtitle,
            3 => TrackKind::Complex,
            16 => TrackKind::Logo,
            18 => TrackKind::Buttons,
            32 => TrackKind::Control,
            other => TrackKind::Other(other),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            TrackKind::Video => "video",
            TrackKind::Audio => "audio",
            TrackKind::Subtitle => "subtitle",
            TrackKind::Complex => "complex",
            TrackKind::Logo => "logo",
            TrackKind::Buttons => "buttons",
            TrackKind::Control => "control",
            TrackKind::Other(_) => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoTrackInfo {
    pub pixel_width: u64,
    pub pixel_height: u64,
    pub display_width: Option<u64>,
    pub display_height: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioTrackInfo {
    pub sampling_rate: f64,
    /// Spec default is 1 when the element is absent.
    pub channels: u64,
    pub bit_depth: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatroskaTrack {
    pub number: u64,
    pub uid: Option<u64>,
    pub kind: TrackKind,
    /// Raw `CodecID`, e.g. `V_MPEG4/ISO/AVC`, `A_AAC`,
    /// `S_TEXT/UTF8`. Empty when the element is absent.
    pub codec_id: String,
    pub codec_name: Option<String>,
    pub name: Option<String>,
    /// ISO 639-2 code; spec default `eng` when absent.
    pub language: String,
    pub language_bcp47: Option<String>,
    pub enabled: bool,
    pub default: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
    /// Nanoseconds per frame/sample when the writer stored it.
    pub default_duration_ns: Option<u64>,
    pub video: Option<VideoTrackInfo>,
    pub audio: Option<AudioTrackInfo>,
}

impl MatroskaTrack {
    /// Human codec label (`H.264`, `AAC`, ...), falling back to
    /// the raw `CodecID` for codecs without a friendly name.
    pub fn codec_label(&self) -> String {
        codec_label(&self.codec_id)
    }

    /// Frames per second implied by `DefaultDuration`, when
    /// present and plausible.
    pub fn fps(&self) -> Option<f64> {
        let ns = self.default_duration_ns?;
        if ns == 0 {
            return None;
        }
        let fps = 1_000_000_000.0 / ns as f64;
        (fps.is_finite() && fps > 0.0 && fps <= 1000.0).then_some(fps)
    }

    /// One-line description for probe output and the UI, e.g.
    /// `Track 3: subtitle SubRip text (S_TEXT/UTF8), eng, forced`.
    pub fn describe(&self) -> String {
        let mut out = format!(
            "Track {}: {} {}",
            self.number,
            self.kind.label(),
            self.codec_label()
        );
        if !self.codec_id.is_empty() && self.codec_label() != self.codec_id {
            out.push_str(&format!(" ({})", self.codec_id));
        }
        match self.kind {
            TrackKind::Video => {
                if let Some(v) = &self.video {
                    out.push_str(&format!(", {}x{}", v.pixel_width, v.pixel_height));
                }
                if let Some(fps) = self.fps() {
                    out.push_str(&format!(", {fps:.2} fps"));
                }
            }
            TrackKind::Audio => {
                if let Some(a) = &self.audio {
                    out.push_str(&format!(
                        ", {} Hz, {} ch",
                        a.sampling_rate.round() as u64,
                        a.channels
                    ));
                    if let Some(bits) = a.bit_depth {
                        out.push_str(&format!(", {bits}-bit"));
                    }
                }
            }
            _ => {}
        }
        let lang = self
            .language_bcp47
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.language);
        if !lang.is_empty() && self.kind != TrackKind::Video {
            out.push_str(&format!(", {lang}"));
        }
        if let Some(name) = self.name.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(", \"{name}\""));
        }
        if self.forced {
            out.push_str(", forced");
        }
        if self.hearing_impaired {
            out.push_str(", hearing impaired");
        }
        if self.default {
            out.push_str(", default");
        }
        if !self.enabled {
            out.push_str(", disabled");
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub title: Option<String>,
    pub start_ticks: u64,
    /// `start_ticks` converted with the file's TimestampScale.
    pub start_secs: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatroskaInfo {
    pub doc_type: DocType,
    pub doc_type_version: Option<u64>,
    pub doc_type_read_version: Option<u64>,
    /// Nanoseconds per timestamp tick (spec default 1,000,000).
    pub timestamp_scale_ns: u64,
    /// Raw `Duration` element, in timestamp ticks.
    pub duration_ticks: Option<f64>,
    /// `duration_ticks * timestamp_scale_ns / 1e9`, when the
    /// writer stored a usable Duration.
    pub duration_secs: Option<f64>,
    pub title: Option<String>,
    pub muxing_app: Option<String>,
    pub writing_app: Option<String>,
    pub tracks: Vec<MatroskaTrack>,
    pub chapters: Vec<Chapter>,
    /// A SeekHead element was present (entries are followed
    /// for metadata the linear scan did not reach).
    pub seek_head_present: bool,
    /// First Cluster `Timestamp`, converted to seconds, when a
    /// Cluster with a Timestamp was found. `None` also when
    /// the buffer ends before any Cluster (head-window probe).
    pub first_cluster_timestamp_secs: Option<f64>,
}

impl MatroskaInfo {
    pub fn first_video_track(&self) -> Option<&MatroskaTrack> {
        self.tracks.iter().find(|t| t.kind == TrackKind::Video)
    }
    pub fn first_audio_track(&self) -> Option<&MatroskaTrack> {
        self.tracks.iter().find(|t| t.kind == TrackKind::Audio)
    }
    pub fn subtitle_tracks(&self) -> impl Iterator<Item = &MatroskaTrack> {
        self.tracks.iter().filter(|t| t.kind == TrackKind::Subtitle)
    }

    /// Probe/UI summary lines: container + duration, one line
    /// per track, chapter count. Formatting only; the caller
    /// adds the honest decode-status line.
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let mut head = self.doc_type.label().to_string();
        if let Some(title) = self.title.as_deref().filter(|s| !s.is_empty()) {
            head.push_str(&format!(" \"{title}\""));
        }
        match self.duration_secs {
            Some(secs) => head.push_str(&format!(", duration {}", format_hms(secs))),
            None => head.push_str(", duration unknown"),
        }
        head.push_str(&format!(", {} track(s)", self.tracks.len()));
        lines.push(head);
        for track in &self.tracks {
            lines.push(track.describe());
        }
        if !self.chapters.is_empty() {
            let first = self.chapters[0]
                .title
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|t| format!(" (first: \"{t}\")"))
                .unwrap_or_default();
            lines.push(format!("{} chapter(s){first}", self.chapters.len()));
        }
        lines
    }
}

fn format_hms(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "--:--".to_string();
    }
    let total = secs.round() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Friendly label for a Matroska `CodecID`. Unknown IDs are
/// returned as-is; an empty ID reads `unknown codec`.
pub fn codec_label(codec_id: &str) -> String {
    let label = match codec_id {
        "" => "unknown codec",
        "V_MPEG4/ISO/AVC" => "H.264",
        "V_MPEGH/ISO/HEVC" => "HEVC/H.265",
        "V_MPEG4/ISO/SP" | "V_MPEG4/ISO/ASP" => "MPEG-4 Part 2",
        "V_MPEG1" => "MPEG-1 video",
        "V_MPEG2" => "MPEG-2 video",
        "V_VP8" => "VP8",
        "V_VP9" => "VP9",
        "V_AV1" => "AV1",
        "V_THEORA" => "Theora",
        "V_REAL/RV10" | "V_REAL/RV20" | "V_REAL/RV30" | "V_REAL/RV40" => "RealVideo",
        "V_MS/VFW/FOURCC" => "Video for Windows",
        "V_UNCOMPRESSED" => "Uncompressed video",
        "V_MJPEG" => "Motion JPEG",
        "V_FFV1" => "FFV1",
        "V_PRORES" => "Apple ProRes",
        "A_AAC" | "A_AAC/MPEG2/LC" | "A_AAC/MPEG4/LC" | "A_AAC/MPEG4/LC/SBR"
        | "A_AAC/MPEG4/LTP" | "A_AAC/MPEG4/MAIN" | "A_AAC/MPEG4/SSR" => "AAC",
        "A_MPEG/L3" => "MP3",
        "A_MPEG/L2" => "MP2",
        "A_MPEG/L1" => "MP1",
        "A_VORBIS" => "Vorbis",
        "A_OPUS" => "Opus",
        "A_FLAC" => "FLAC",
        "A_AC3" => "AC-3",
        "A_EAC3" => "E-AC-3",
        "A_DTS" => "DTS",
        "A_TRUEHD" => "Dolby TrueHD",
        "A_PCM/INT/LIT" | "A_PCM/INT/BIG" => "PCM",
        "A_PCM/FLOAT/IEEE" => "PCM float",
        "A_MS/ACM" => "ACM audio",
        "A_ALAC" => "ALAC",
        "S_TEXT/UTF8" => "SubRip text",
        "S_TEXT/ASS" | "S_ASS" => "ASS subtitles",
        "S_TEXT/SSA" | "S_SSA" => "SSA subtitles",
        "S_TEXT/WEBVTT" => "WebVTT subtitles",
        "S_VOBSUB" => "VobSub subtitles",
        "S_HDMV/PGS" => "PGS subtitles",
        "S_DVBSUB" => "DVB subtitles",
        "S_KATE" => "Kate subtitles",
        other => return other.to_string(),
    };
    label.to_string()
}

/// True when the leading bytes are the EBML magic. Note this
/// only proves EBML, not Matroska/WebM — [`parse_matroska`]
/// checks the DocType.
pub fn looks_like_ebml(head: &[u8]) -> bool {
    head.len() >= 4 && head[..4] == EBML_MAGIC
}

// ------------------------------------------------------------------
// EBML primitive readers
// ------------------------------------------------------------------

/// One element header: ID, payload size (`None` = unknown size,
/// all data bits set), and where the payload starts.
struct Header {
    id: u32,
    size: Option<u64>,
    body_start: usize,
}

struct Parser<'a> {
    data: &'a [u8],
    elements_seen: usize,
}

impl<'a> Parser<'a> {
    fn count_element(&mut self) -> Result<()> {
        self.elements_seen += 1;
        if self.elements_seen > MAX_ELEMENTS {
            return invalid("too many EBML elements");
        }
        Ok(())
    }

    /// Read an element header at `pos`, not reading past `end`.
    fn header(&mut self, pos: usize, end: usize) -> Result<Header> {
        self.count_element()?;
        let first = *self
            .data
            .get(pos)
            .filter(|_| pos < end)
            .ok_or_else(|| MatroskaError::Invalid("truncated element ID".into()))?;
        if first == 0 {
            return invalid("element ID starts with a zero byte");
        }
        let id_width = first.leading_zeros() as usize + 1;
        if id_width > 4 {
            return invalid(format!("element ID width {id_width} exceeds 4 bytes"));
        }
        let id_end = pos
            .checked_add(id_width)
            .filter(|&e| e <= end && e <= self.data.len())
            .ok_or_else(|| MatroskaError::Invalid("truncated element ID".into()))?;
        let mut id_val: u32 = 0;
        for &b in &self.data[pos..id_end] {
            id_val = (id_val << 8) | b as u32;
        }
        let size_first = *self
            .data
            .get(id_end)
            .filter(|_| id_end < end)
            .ok_or_else(|| MatroskaError::Invalid("truncated element size".into()))?;
        if size_first == 0 {
            return invalid("element size starts with a zero byte");
        }
        let size_width = size_first.leading_zeros() as usize + 1;
        // size_first != 0, so width is 1..=8.
        let body_start = id_end
            .checked_add(size_width)
            .filter(|&e| e <= end && e <= self.data.len())
            .ok_or_else(|| MatroskaError::Invalid("truncated element size".into()))?;
        let mut value: u64 = (size_first as u64) & (0xFFu64 >> size_width);
        for &b in &self.data[id_end + 1..body_start] {
            value = (value << 8) | b as u64;
        }
        let unknown = value == (1u64 << (7 * size_width)) - 1;
        Ok(Header {
            id: id_val,
            size: if unknown { None } else { Some(value) },
            body_start,
        })
    }

    /// Payload end for a known-size element, checked against
    /// the parent's end and the buffer.
    fn body_end(&self, header: &Header, parent_end: usize) -> Result<usize> {
        let size = header.size.ok_or_else(|| {
            MatroskaError::Invalid("unknown-size element not allowed here".into())
        })?;
        let end = header
            .body_start
            .checked_add(size as usize)
            .filter(|&e| e <= parent_end && e <= self.data.len())
            .ok_or_else(|| {
                MatroskaError::Invalid(format!(
                    "element {:#x} size {size} extends past its parent or the buffer",
                    header.id
                ))
            })?;
        Ok(end)
    }

    fn uint(&self, start: usize, end: usize) -> Result<u64> {
        let len = end - start;
        if len > 8 {
            return invalid(format!("unsigned integer element is {len} bytes (max 8)"));
        }
        let mut value: u64 = 0;
        for &b in &self.data[start..end] {
            value = (value << 8) | b as u64;
        }
        Ok(value)
    }

    fn float(&self, start: usize, end: usize) -> Result<f64> {
        match end - start {
            0 => Ok(0.0),
            4 => Ok(f32::from_be_bytes([
                self.data[start],
                self.data[start + 1],
                self.data[start + 2],
                self.data[start + 3],
            ]) as f64),
            8 => {
                let mut bytes = [0u8; 8];
                bytes.copy_from_slice(&self.data[start..end]);
                Ok(f64::from_be_bytes(bytes))
            }
            n => invalid(format!("float element is {n} bytes (must be 0, 4 or 8)")),
        }
    }

    fn string(&self, start: usize, end: usize) -> Result<String> {
        if (end - start) as u64 > MAX_STRING_BYTES {
            return invalid(format!(
                "string element is {} bytes (cap {MAX_STRING_BYTES})",
                end - start
            ));
        }
        let raw = &self.data[start..end];
        let raw = match raw.iter().rposition(|&b| b != 0) {
            Some(last) => &raw[..=last],
            None => &raw[..0],
        };
        Ok(String::from_utf8_lossy(raw).into_owned())
    }

    /// Iterate the children of a master element body
    /// `[start, end)`, calling `f` with each child header and
    /// its checked payload range. Unknown-size children are an
    /// error here (only Segment/Cluster may be unknown-size,
    /// and those are walked by the top-level scan).
    fn children(
        &mut self,
        start: usize,
        end: usize,
        mut f: impl FnMut(&mut Parser<'a>, u32, usize, usize) -> Result<()>,
    ) -> Result<()> {
        let mut pos = start;
        while pos < end {
            let header = self.header(pos, end)?;
            let child_end = self.body_end(&header, end)?;
            f(self, header.id, header.body_start, child_end)?;
            pos = child_end;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------
// Document walk
// ------------------------------------------------------------------

/// Mutable accumulation while walking; converted to
/// [`MatroskaInfo`] once the TimestampScale is known.
#[derive(Default)]
struct Accum {
    doc_type: Option<DocType>,
    doc_type_version: Option<u64>,
    doc_type_read_version: Option<u64>,
    timestamp_scale_ns: Option<u64>,
    duration_ticks: Option<f64>,
    title: Option<String>,
    muxing_app: Option<String>,
    writing_app: Option<String>,
    tracks: Vec<MatroskaTrack>,
    chapters: Vec<(Option<String>, u64)>,
    seek_head_present: bool,
    seek_entries: Vec<(u32, u64)>,
    first_cluster_ticks: Option<u64>,
    saw_info: bool,
    saw_tracks: bool,
    saw_chapters: bool,
}

/// Parse the metadata level of a Matroska/WebM file (or a head
/// window of one). See the module docs for what is and is not
/// claimed.
pub fn parse_matroska(data: &[u8]) -> Result<MatroskaInfo> {
    if !looks_like_ebml(data) {
        return invalid("not an EBML file (missing 1A 45 DF A3 magic)");
    }
    let mut parser = Parser {
        data,
        elements_seen: 0,
    };
    let mut acc = Accum::default();

    // EBML header element.
    let header = parser.header(0, data.len())?;
    if header.id != id::EBML {
        return invalid("first element is not the EBML header");
    }
    let header_size = header
        .size
        .ok_or_else(|| MatroskaError::Invalid("EBML header has unknown size".into()))?;
    if header_size > MAX_HEADER_BYTES {
        return invalid(format!(
            "EBML header is {header_size} bytes (cap {MAX_HEADER_BYTES})"
        ));
    }
    let header_end = parser.body_end(&header, data.len())?;
    parse_ebml_header(&mut parser, header.body_start, header_end, &mut acc)?;
    let doc_type = acc
        .doc_type
        .ok_or_else(|| MatroskaError::Invalid("EBML header has no DocType".into()))?;

    // Segment: the next non-Void/CRC top-level element.
    let mut pos = header_end;
    let (segment_start, segment_end) = loop {
        if pos >= data.len() {
            return invalid("no Segment element after the EBML header");
        }
        let element = parser.header(pos, data.len())?;
        match element.id {
            id::SEGMENT => {
                // Unknown size, or a size past the buffer (head
                // window of a large file): clamp to the buffer.
                let end = match element.size {
                    Some(size) => element
                        .body_start
                        .saturating_add(size as usize)
                        .min(data.len()),
                    None => data.len(),
                };
                break (element.body_start, end);
            }
            id::VOID | id::CRC32 => {
                pos = parser.body_end(&element, data.len())?;
            }
            other => {
                return invalid(format!(
                    "expected Segment after EBML header, found element {other:#x}"
                ));
            }
        }
    };

    scan_segment(&mut parser, segment_start, segment_end, &mut acc)?;

    // Follow SeekHead entries for metadata the linear scan did
    // not reach (e.g. Tracks stored after the first Cluster).
    // A seek target that does not parse is ignored: the linear
    // scan is authoritative, and a stale SeekHead must not
    // fail an otherwise readable file.
    let entries = acc.seek_entries.clone();
    for (seek_id, seek_pos) in entries {
        let wanted = match seek_id {
            id::INFO => !acc.saw_info,
            id::TRACKS => !acc.saw_tracks,
            id::CHAPTERS => !acc.saw_chapters,
            _ => false,
        };
        if !wanted {
            continue;
        }
        let Some(abs) = segment_start.checked_add(seek_pos as usize) else {
            continue;
        };
        if abs >= data.len() {
            continue;
        }
        let Ok(element) = parser.header(abs, data.len()) else {
            continue;
        };
        if element.id != seek_id {
            continue;
        }
        let Ok(end) = parser.body_end(&element, data.len()) else {
            continue;
        };
        let _ = parse_metadata_element(&mut parser, seek_id, element.body_start, end, &mut acc);
    }

    let timestamp_scale_ns = acc.timestamp_scale_ns.unwrap_or(1_000_000);
    let ticks_to_secs = |ticks: f64| ticks * timestamp_scale_ns as f64 / 1_000_000_000.0;
    let duration_secs = acc
        .duration_ticks
        .filter(|t| t.is_finite() && *t >= 0.0)
        .map(ticks_to_secs);
    Ok(MatroskaInfo {
        doc_type,
        doc_type_version: acc.doc_type_version,
        doc_type_read_version: acc.doc_type_read_version,
        timestamp_scale_ns,
        duration_ticks: acc.duration_ticks,
        duration_secs,
        title: acc.title,
        muxing_app: acc.muxing_app,
        writing_app: acc.writing_app,
        tracks: acc.tracks,
        chapters: acc
            .chapters
            .into_iter()
            .map(|(title, start_ticks)| Chapter {
                title,
                start_ticks,
                start_secs: ticks_to_secs(start_ticks as f64),
            })
            .collect(),
        seek_head_present: acc.seek_head_present,
        first_cluster_timestamp_secs: acc.first_cluster_ticks.map(|t| ticks_to_secs(t as f64)),
    })
}

fn parse_ebml_header(parser: &mut Parser, start: usize, end: usize, acc: &mut Accum) -> Result<()> {
    let mut doc_type_raw: Option<String> = None;
    parser.children(start, end, |p, elem_id, s, e| {
        match elem_id {
            id::DOC_TYPE => doc_type_raw = Some(p.string(s, e)?),
            id::DOC_TYPE_VERSION => acc.doc_type_version = Some(p.uint(s, e)?),
            id::DOC_TYPE_READ_VERSION => acc.doc_type_read_version = Some(p.uint(s, e)?),
            _ => {}
        }
        Ok(())
    })?;
    match doc_type_raw.as_deref() {
        Some("matroska") => acc.doc_type = Some(DocType::Matroska),
        Some("webm") => acc.doc_type = Some(DocType::WebM),
        Some(other) => {
            return Err(MatroskaError::Unsupported(format!(
                "EBML DocType {other:?} (only \"matroska\" and \"webm\" are demuxed)"
            )));
        }
        None => {}
    }
    Ok(())
}

/// Linear scan of Segment children. Stops at the first Cluster
/// (after reading its Timestamp): cluster payloads are not
/// demuxed, and metadata after them is reached via SeekHead.
fn scan_segment(parser: &mut Parser, start: usize, end: usize, acc: &mut Accum) -> Result<()> {
    let mut pos = start;
    while pos < end {
        let element = parser.header(pos, end)?;
        match element.id {
            id::CLUSTER => {
                // Unknown-size or buffer-clamped: either way we
                // only peek at the leading children.
                let cluster_end = match element.size {
                    Some(size) => element.body_start.saturating_add(size as usize).min(end),
                    None => end,
                };
                acc.first_cluster_ticks =
                    cluster_timestamp(parser, element.body_start, cluster_end);
                return Ok(());
            }
            id::INFO | id::TRACKS | id::CHAPTERS | id::SEEK_HEAD => {
                // Metadata must be fully inside the buffer; a
                // claim past it is malformed (or a head window
                // too small to trust), never half-parsed.
                let elem_end = parser.body_end(&element, end)?;
                parse_metadata_element(parser, element.id, element.body_start, elem_end, acc)?;
                pos = elem_end;
            }
            _ => {
                // Tags/Cues/Attachments/Void/CRC/unknown: skip
                // by size. Unknown size is only legal for
                // Segment/Cluster, so anything else stops the
                // scan as malformed; a known size past the
                // buffer means the buffer is a head window and
                // the metadata we needed is already behind us.
                let Some(size) = element.size else {
                    return invalid(format!(
                        "element {:#x} has unknown size (only Segment/Cluster may)",
                        element.id
                    ));
                };
                match element.body_start.checked_add(size as usize) {
                    Some(elem_end) if elem_end <= end => pos = elem_end,
                    _ => return Ok(()),
                }
            }
        }
    }
    Ok(())
}

fn parse_metadata_element(
    parser: &mut Parser,
    elem_id: u32,
    start: usize,
    end: usize,
    acc: &mut Accum,
) -> Result<()> {
    match elem_id {
        id::INFO => {
            acc.saw_info = true;
            parse_info(parser, start, end, acc)
        }
        id::TRACKS => {
            acc.saw_tracks = true;
            parse_tracks(parser, start, end, acc)
        }
        id::CHAPTERS => {
            acc.saw_chapters = true;
            parse_chapters(parser, start, end, acc)
        }
        id::SEEK_HEAD => {
            acc.seek_head_present = true;
            parse_seek_head(parser, start, end, acc)
        }
        _ => Ok(()),
    }
}

fn parse_seek_head(parser: &mut Parser, start: usize, end: usize, acc: &mut Accum) -> Result<()> {
    parser.children(start, end, |p, elem_id, s, e| {
        if elem_id != id::SEEK || acc.seek_entries.len() >= MAX_SEEK_ENTRIES {
            return Ok(());
        }
        let mut seek_id: Option<u32> = None;
        let mut seek_pos: Option<u64> = None;
        p.children(s, e, |p2, child_id, cs, ce| {
            match child_id {
                id::SEEK_ID => {
                    let raw = &p2.data[cs..ce];
                    if !raw.is_empty() && raw.len() <= 4 {
                        let mut value: u32 = 0;
                        for &b in raw {
                            value = (value << 8) | b as u32;
                        }
                        seek_id = Some(value);
                    }
                }
                id::SEEK_POSITION => seek_pos = Some(p2.uint(cs, ce)?),
                _ => {}
            }
            Ok(())
        })?;
        if let (Some(seek_id), Some(seek_pos)) = (seek_id, seek_pos) {
            acc.seek_entries.push((seek_id, seek_pos));
        }
        Ok(())
    })
}

fn parse_info(parser: &mut Parser, start: usize, end: usize, acc: &mut Accum) -> Result<()> {
    parser.children(start, end, |p, elem_id, s, e| {
        match elem_id {
            id::TIMESTAMP_SCALE => {
                let scale = p.uint(s, e)?;
                if scale == 0 {
                    return invalid("TimestampScale is zero");
                }
                acc.timestamp_scale_ns = Some(scale);
            }
            id::DURATION => acc.duration_ticks = Some(p.float(s, e)?),
            id::TITLE => acc.title = Some(p.string(s, e)?),
            id::MUXING_APP => acc.muxing_app = Some(p.string(s, e)?),
            id::WRITING_APP => acc.writing_app = Some(p.string(s, e)?),
            _ => {}
        }
        Ok(())
    })
}

fn parse_tracks(parser: &mut Parser, start: usize, end: usize, acc: &mut Accum) -> Result<()> {
    parser.children(start, end, |p, elem_id, s, e| {
        if elem_id != id::TRACK_ENTRY {
            return Ok(());
        }
        if acc.tracks.len() >= MAX_TRACKS {
            return invalid(format!("more than {MAX_TRACKS} tracks"));
        }
        let fallback_number = acc.tracks.len() as u64 + 1;
        let track = parse_track_entry(p, s, e, fallback_number)?;
        acc.tracks.push(track);
        Ok(())
    })
}

fn parse_track_entry(
    parser: &mut Parser,
    start: usize,
    end: usize,
    fallback_number: u64,
) -> Result<MatroskaTrack> {
    let mut track = MatroskaTrack {
        number: fallback_number,
        uid: None,
        kind: TrackKind::Other(0),
        codec_id: String::new(),
        codec_name: None,
        name: None,
        language: "eng".to_string(),
        language_bcp47: None,
        enabled: true,
        default: true,
        forced: false,
        hearing_impaired: false,
        default_duration_ns: None,
        video: None,
        audio: None,
    };
    parser.children(start, end, |p, elem_id, s, e| {
        match elem_id {
            id::TRACK_NUMBER => track.number = p.uint(s, e)?,
            id::TRACK_UID => track.uid = Some(p.uint(s, e)?),
            id::TRACK_TYPE => track.kind = TrackKind::from_raw(p.uint(s, e)?),
            id::FLAG_ENABLED => track.enabled = p.uint(s, e)? != 0,
            id::FLAG_DEFAULT => track.default = p.uint(s, e)? != 0,
            id::FLAG_FORCED => track.forced = p.uint(s, e)? != 0,
            id::FLAG_HEARING_IMPAIRED => track.hearing_impaired = p.uint(s, e)? != 0,
            id::NAME => track.name = Some(p.string(s, e)?),
            id::LANGUAGE => track.language = p.string(s, e)?,
            id::LANGUAGE_BCP47 => track.language_bcp47 = Some(p.string(s, e)?),
            id::CODEC_ID => track.codec_id = p.string(s, e)?,
            id::CODEC_NAME => track.codec_name = Some(p.string(s, e)?),
            id::DEFAULT_DURATION => track.default_duration_ns = Some(p.uint(s, e)?),
            id::VIDEO => {
                let mut video = VideoTrackInfo {
                    pixel_width: 0,
                    pixel_height: 0,
                    display_width: None,
                    display_height: None,
                };
                p.children(s, e, |p2, child_id, cs, ce| {
                    match child_id {
                        id::PIXEL_WIDTH => video.pixel_width = p2.uint(cs, ce)?,
                        id::PIXEL_HEIGHT => video.pixel_height = p2.uint(cs, ce)?,
                        id::DISPLAY_WIDTH => video.display_width = Some(p2.uint(cs, ce)?),
                        id::DISPLAY_HEIGHT => video.display_height = Some(p2.uint(cs, ce)?),
                        _ => {}
                    }
                    Ok(())
                })?;
                track.video = Some(video);
            }
            id::AUDIO => {
                let mut audio = AudioTrackInfo {
                    sampling_rate: 0.0,
                    channels: 1,
                    bit_depth: None,
                };
                p.children(s, e, |p2, child_id, cs, ce| {
                    match child_id {
                        id::SAMPLING_FREQUENCY => {
                            let rate = p2.float(cs, ce)?;
                            if rate.is_finite() && rate > 0.0 {
                                audio.sampling_rate = rate;
                            }
                        }
                        id::CHANNELS => audio.channels = p2.uint(cs, ce)?,
                        id::BIT_DEPTH => audio.bit_depth = Some(p2.uint(cs, ce)?),
                        _ => {}
                    }
                    Ok(())
                })?;
                track.audio = Some(audio);
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(track)
}

fn parse_chapters(parser: &mut Parser, start: usize, end: usize, acc: &mut Accum) -> Result<()> {
    parser.children(start, end, |p, elem_id, s, e| {
        if elem_id == id::EDITION_ENTRY {
            p.children(s, e, |p2, child_id, cs, ce| {
                if child_id == id::CHAPTER_ATOM {
                    parse_chapter_atom(p2, cs, ce, acc, 0)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    })
}

fn parse_chapter_atom(
    parser: &mut Parser,
    start: usize,
    end: usize,
    acc: &mut Accum,
    depth: usize,
) -> Result<()> {
    if acc.chapters.len() >= MAX_CHAPTERS {
        return invalid(format!("more than {MAX_CHAPTERS} chapters"));
    }
    let mut title: Option<String> = None;
    let mut start_ticks: u64 = 0;
    let mut nested: Vec<(usize, usize)> = Vec::new();
    parser.children(start, end, |p, elem_id, s, e| {
        match elem_id {
            id::CHAPTER_TIME_START => start_ticks = p.uint(s, e)?,
            id::CHAPTER_DISPLAY => {
                if title.is_none() {
                    p.children(s, e, |p2, child_id, cs, ce| {
                        if child_id == id::CHAP_STRING && title.is_none() {
                            title = Some(p2.string(cs, ce)?);
                        }
                        Ok(())
                    })?;
                }
            }
            id::CHAPTER_ATOM => nested.push((s, e)),
            _ => {}
        }
        Ok(())
    })?;
    acc.chapters.push((title, start_ticks));
    if depth < MAX_CHAPTER_DEPTH {
        for (s, e) in nested {
            parse_chapter_atom(parser, s, e, acc, depth + 1)?;
        }
    }
    Ok(())
}

/// Peek at the first Cluster's leading children for its
/// Timestamp. Any structural problem just yields `None`: the
/// cluster payload is not ours to validate at probe level.
fn cluster_timestamp(parser: &mut Parser, start: usize, end: usize) -> Option<u64> {
    let mut pos = start;
    for _ in 0..MAX_CLUSTER_SCAN {
        if pos >= end {
            return None;
        }
        let element = parser.header(pos, end).ok()?;
        match element.id {
            id::CLUSTER_TIMESTAMP => {
                let elem_end = parser.body_end(&element, end).ok()?;
                return parser.uint(element.body_start, elem_end).ok();
            }
            id::SIMPLE_BLOCK | id::BLOCK_GROUP => return None,
            _ => {
                let size = element.size?;
                pos = element.body_start.checked_add(size as usize)?;
                if pos > end {
                    return None;
                }
            }
        }
    }
    None
}

// ------------------------------------------------------------------
// Tests: hand-encoded synthetic EBML fixtures (no binary blobs).
// ------------------------------------------------------------------

#[cfg(test)]
pub(crate) mod test_fixtures {
    use super::id;

    pub fn id_bytes(id_val: u32) -> Vec<u8> {
        let width = if id_val > 0xFF_FFFF {
            4
        } else if id_val > 0xFFFF {
            3
        } else if id_val > 0xFF {
            2
        } else {
            1
        };
        id_val.to_be_bytes()[4 - width..].to_vec()
    }

    pub fn size_bytes(size: usize) -> Vec<u8> {
        for width in 1..=8usize {
            if (size as u64) < (1u64 << (7 * width)) - 1 {
                let value = (size as u64) | (1u64 << (7 * width));
                return value.to_be_bytes()[8 - width..].to_vec();
            }
        }
        panic!("size too large for fixture");
    }

    pub fn elem(id_val: u32, body: &[u8]) -> Vec<u8> {
        let mut out = id_bytes(id_val);
        out.extend(size_bytes(body.len()));
        out.extend_from_slice(body);
        out
    }

    /// Element with a caller-supplied (possibly lying) size field.
    pub fn elem_raw_size(id_val: u32, size_field: &[u8], body: &[u8]) -> Vec<u8> {
        let mut out = id_bytes(id_val);
        out.extend_from_slice(size_field);
        out.extend_from_slice(body);
        out
    }

    pub fn uint_elem(id_val: u32, value: u64) -> Vec<u8> {
        let bytes = value.to_be_bytes();
        let first = bytes.iter().position(|&b| b != 0).unwrap_or(7);
        elem(id_val, &bytes[first..])
    }

    pub fn uint_elem_fixed(id_val: u32, value: u64, width: usize) -> Vec<u8> {
        elem(id_val, &value.to_be_bytes()[8 - width..])
    }

    pub fn str_elem(id_val: u32, value: &str) -> Vec<u8> {
        elem(id_val, value.as_bytes())
    }

    pub fn f64_elem(id_val: u32, value: f64) -> Vec<u8> {
        elem(id_val, &value.to_be_bytes())
    }

    pub fn f32_elem(id_val: u32, value: f32) -> Vec<u8> {
        elem(id_val, &value.to_be_bytes())
    }

    pub fn concat(parts: &[Vec<u8>]) -> Vec<u8> {
        parts.concat()
    }

    pub fn ebml_header(doc_type: &str) -> Vec<u8> {
        elem(
            id::EBML,
            &concat(&[
                uint_elem(0x4286, 1), // EBMLVersion
                uint_elem(0x42F7, 4), // EBMLMaxIDLength
                uint_elem(0x42F3, 8), // EBMLMaxSizeLength
                str_elem(id::DOC_TYPE, doc_type),
                uint_elem(id::DOC_TYPE_VERSION, 4),
                uint_elem(id::DOC_TYPE_READ_VERSION, 2),
            ]),
        )
    }

    pub fn track_entry(parts: &[Vec<u8>]) -> Vec<u8> {
        elem(id::TRACK_ENTRY, &concat(parts))
    }

    /// Multi-track Matroska sample: H.264 video, AAC + AC-3
    /// audio, forced English SRT + Japanese ASS subtitles,
    /// chapters, and a first Cluster. Duration 5,400 s at the
    /// default 1 ms TimestampScale.
    pub fn sample_mkv() -> Vec<u8> {
        let info = elem(
            id::INFO,
            &concat(&[
                uint_elem(id::TIMESTAMP_SCALE, 1_000_000),
                f64_elem(id::DURATION, 5_400_000.0),
                str_elem(id::TITLE, "The Quiet Harbor"),
                str_elem(id::MUXING_APP, "Crabby test muxer"),
                str_elem(id::WRITING_APP, "Crabby test writer"),
            ]),
        );
        let video_track = track_entry(&[
            uint_elem(id::TRACK_NUMBER, 1),
            uint_elem(id::TRACK_UID, 101),
            uint_elem(id::TRACK_TYPE, 1),
            uint_elem(id::FLAG_DEFAULT, 1),
            str_elem(id::CODEC_ID, "V_MPEG4/ISO/AVC"),
            uint_elem(id::DEFAULT_DURATION, 41_708_333),
            elem(
                id::VIDEO,
                &concat(&[
                    uint_elem(id::PIXEL_WIDTH, 1920),
                    uint_elem(id::PIXEL_HEIGHT, 1080),
                ]),
            ),
        ]);
        let audio_en = track_entry(&[
            uint_elem(id::TRACK_NUMBER, 2),
            uint_elem(id::TRACK_TYPE, 2),
            uint_elem(id::FLAG_DEFAULT, 1),
            str_elem(id::NAME, "English 5.1"),
            str_elem(id::LANGUAGE, "eng"),
            str_elem(id::CODEC_ID, "A_AAC"),
            elem(
                id::AUDIO,
                &concat(&[
                    f64_elem(id::SAMPLING_FREQUENCY, 48_000.0),
                    uint_elem(id::CHANNELS, 6),
                ]),
            ),
        ]);
        let audio_es = track_entry(&[
            uint_elem(id::TRACK_NUMBER, 3),
            uint_elem(id::TRACK_TYPE, 2),
            uint_elem(id::FLAG_DEFAULT, 0),
            str_elem(id::LANGUAGE, "spa"),
            str_elem(id::CODEC_ID, "A_AC3"),
            elem(
                id::AUDIO,
                &concat(&[
                    f64_elem(id::SAMPLING_FREQUENCY, 48_000.0),
                    uint_elem(id::CHANNELS, 2),
                ]),
            ),
        ]);
        let sub_en = track_entry(&[
            uint_elem(id::TRACK_NUMBER, 4),
            uint_elem(id::TRACK_TYPE, 17),
            uint_elem(id::FLAG_DEFAULT, 0),
            uint_elem(id::FLAG_FORCED, 1),
            str_elem(id::NAME, "English forced"),
            str_elem(id::LANGUAGE, "eng"),
            str_elem(id::CODEC_ID, "S_TEXT/UTF8"),
        ]);
        let sub_ja = track_entry(&[
            uint_elem(id::TRACK_NUMBER, 5),
            uint_elem(id::TRACK_TYPE, 17),
            uint_elem(id::FLAG_DEFAULT, 0),
            uint_elem(id::FLAG_HEARING_IMPAIRED, 1),
            str_elem(id::LANGUAGE, "jpn"),
            str_elem(id::LANGUAGE_BCP47, "ja"),
            str_elem(id::CODEC_ID, "S_TEXT/ASS"),
        ]);
        let tracks = elem(
            id::TRACKS,
            &concat(&[video_track, audio_en, audio_es, sub_en, sub_ja]),
        );
        let chapter = |title: &str, start: u64| {
            elem(
                id::CHAPTER_ATOM,
                &concat(&[
                    uint_elem(id::CHAPTER_TIME_START, start),
                    elem(id::CHAPTER_DISPLAY, &str_elem(id::CHAP_STRING, title)),
                ]),
            )
        };
        let chapters = elem(
            id::CHAPTERS,
            &elem(
                id::EDITION_ENTRY,
                &concat(&[chapter("Opening", 0), chapter("The Harbor", 600_000)]),
            ),
        );
        let cluster = elem(
            id::CLUSTER,
            &concat(&[
                uint_elem(id::CLUSTER_TIMESTAMP, 0),
                elem(id::SIMPLE_BLOCK, &[0x81, 0, 0, 0x80, 0x00]),
            ]),
        );
        let segment = elem(id::SEGMENT, &concat(&[info, tracks, chapters, cluster]));
        concat(&[ebml_header("matroska"), segment])
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::*;
    use super::*;

    #[test]
    fn sample_mkv_full_probe() {
        let info = parse_matroska(&sample_mkv()).unwrap();
        assert_eq!(info.doc_type, DocType::Matroska);
        assert_eq!(info.doc_type_version, Some(4));
        assert_eq!(info.timestamp_scale_ns, 1_000_000);
        assert_eq!(info.duration_secs, Some(5400.0));
        assert_eq!(info.title.as_deref(), Some("The Quiet Harbor"));
        assert_eq!(info.muxing_app.as_deref(), Some("Crabby test muxer"));
        assert_eq!(info.writing_app.as_deref(), Some("Crabby test writer"));
        assert_eq!(info.first_cluster_timestamp_secs, Some(0.0));
        assert_eq!(info.tracks.len(), 5);

        let video = &info.tracks[0];
        assert_eq!(video.kind, TrackKind::Video);
        assert_eq!(video.codec_label(), "H.264");
        assert_eq!(video.uid, Some(101));
        assert!(video.default && video.enabled && !video.forced);
        let dims = video.video.unwrap();
        assert_eq!((dims.pixel_width, dims.pixel_height), (1920, 1080));
        let fps = video.fps().unwrap();
        assert!((fps - 23.976).abs() < 0.01, "{fps}");

        let audio = &info.tracks[1];
        assert_eq!(audio.kind, TrackKind::Audio);
        assert_eq!(audio.codec_label(), "AAC");
        assert_eq!(audio.language, "eng");
        assert_eq!(audio.name.as_deref(), Some("English 5.1"));
        let a = audio.audio.unwrap();
        assert_eq!(a.sampling_rate, 48_000.0);
        assert_eq!(a.channels, 6);

        assert_eq!(info.tracks[2].codec_label(), "AC-3");
        assert_eq!(info.tracks[2].language, "spa");
        assert!(!info.tracks[2].default);

        let subs: Vec<_> = info.subtitle_tracks().collect();
        assert_eq!(subs.len(), 2);
        assert!(subs[0].forced);
        assert_eq!(subs[0].codec_label(), "SubRip text");
        assert!(subs[1].hearing_impaired);
        assert_eq!(subs[1].language_bcp47.as_deref(), Some("ja"));

        assert_eq!(info.chapters.len(), 2);
        assert_eq!(info.chapters[0].title.as_deref(), Some("Opening"));
        assert_eq!(info.chapters[1].start_secs, 600.0);

        let lines = info.summary_lines();
        assert!(lines[0].contains("Matroska"), "{lines:?}");
        assert!(lines[0].contains("1:30:00"), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("1920x1080")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("forced")), "{lines:?}");
    }

    #[test]
    fn webm_doctype_and_codecs() {
        let tracks = elem(
            id::TRACKS,
            &concat(&[
                track_entry(&[
                    uint_elem(id::TRACK_NUMBER, 1),
                    uint_elem(id::TRACK_TYPE, 1),
                    str_elem(id::CODEC_ID, "V_VP9"),
                    elem(
                        id::VIDEO,
                        &concat(&[
                            uint_elem(id::PIXEL_WIDTH, 1280),
                            uint_elem(id::PIXEL_HEIGHT, 720),
                        ]),
                    ),
                ]),
                track_entry(&[
                    uint_elem(id::TRACK_NUMBER, 2),
                    uint_elem(id::TRACK_TYPE, 2),
                    str_elem(id::CODEC_ID, "A_OPUS"),
                    elem(id::AUDIO, &f32_elem(id::SAMPLING_FREQUENCY, 48_000.0)),
                ]),
            ]),
        );
        let info_elem = elem(
            id::INFO,
            &concat(&[
                uint_elem(id::TIMESTAMP_SCALE, 1_000_000),
                f32_elem(id::DURATION, 12_500.0),
            ]),
        );
        let file = concat(&[
            ebml_header("webm"),
            elem(id::SEGMENT, &concat(&[info_elem, tracks])),
        ]);
        let info = parse_matroska(&file).unwrap();
        assert_eq!(info.doc_type, DocType::WebM);
        assert_eq!(info.duration_secs, Some(12.5));
        assert_eq!(info.tracks[0].codec_label(), "VP9");
        assert_eq!(info.tracks[1].codec_label(), "Opus");
        // Channels element absent: spec default 1.
        assert_eq!(info.tracks[1].audio.unwrap().channels, 1);
        assert_eq!(info.first_cluster_timestamp_secs, None);
    }

    #[test]
    fn duration_math_uses_timestamp_scale() {
        // Scale 500 us/tick, Duration 20,000 ticks = 10 s.
        let info_elem = elem(
            id::INFO,
            &concat(&[
                uint_elem(id::TIMESTAMP_SCALE, 500_000),
                f64_elem(id::DURATION, 20_000.0),
            ]),
        );
        let cluster = elem(id::CLUSTER, &uint_elem(id::CLUSTER_TIMESTAMP, 2_000));
        let file = concat(&[
            ebml_header("matroska"),
            elem(id::SEGMENT, &concat(&[info_elem, cluster])),
        ]);
        let info = parse_matroska(&file).unwrap();
        assert_eq!(info.duration_secs, Some(10.0));
        assert_eq!(info.first_cluster_timestamp_secs, Some(1.0));
        assert!(info.tracks.is_empty());
    }

    #[test]
    fn unknown_size_segment_and_cluster() {
        let info_elem = elem(id::INFO, &f64_elem(id::DURATION, 60_000.0));
        let tracks = elem(
            id::TRACKS,
            &track_entry(&[
                uint_elem(id::TRACK_NUMBER, 1),
                uint_elem(id::TRACK_TYPE, 1),
                str_elem(id::CODEC_ID, "V_AV1"),
            ]),
        );
        // Cluster with unknown size (0xFF), Segment unknown size.
        let cluster_body = concat(&[
            uint_elem(id::CLUSTER_TIMESTAMP, 5_000),
            elem(id::SIMPLE_BLOCK, &[0x81, 0, 0, 0x80, 1, 2, 3]),
        ]);
        let cluster = elem_raw_size(id::CLUSTER, &[0xFF], &cluster_body);
        let segment_body = concat(&[info_elem, tracks, cluster]);
        let segment = elem_raw_size(id::SEGMENT, &[0xFF], &segment_body);
        let file = concat(&[ebml_header("matroska"), segment]);
        let info = parse_matroska(&file).unwrap();
        assert_eq!(info.duration_secs, Some(60.0));
        assert_eq!(info.tracks.len(), 1);
        assert_eq!(info.tracks[0].codec_label(), "AV1");
        assert_eq!(info.first_cluster_timestamp_secs, Some(5.0));
    }

    #[test]
    fn seek_head_recovers_tracks_after_cluster() {
        let tracks = elem(
            id::TRACKS,
            &track_entry(&[
                uint_elem(id::TRACK_NUMBER, 1),
                uint_elem(id::TRACK_TYPE, 2),
                str_elem(id::CODEC_ID, "A_FLAC"),
                elem(
                    id::AUDIO,
                    &concat(&[
                        f64_elem(id::SAMPLING_FREQUENCY, 44_100.0),
                        uint_elem(id::CHANNELS, 2),
                        uint_elem(id::BIT_DEPTH, 16),
                    ]),
                ),
            ]),
        );
        let cluster = elem(
            id::CLUSTER,
            &concat(&[
                uint_elem(id::CLUSTER_TIMESTAMP, 1_000),
                elem(id::SIMPLE_BLOCK, &[0x81, 0, 0, 0x80, 9]),
            ]),
        );
        // Fixed-width SeekPosition keeps the SeekHead length
        // stable while we compute the Tracks offset.
        let seek_head = |tracks_pos: u64| {
            elem(
                id::SEEK_HEAD,
                &elem(
                    id::SEEK,
                    &concat(&[
                        elem(id::SEEK_ID, &id_bytes(id::TRACKS)),
                        uint_elem_fixed(id::SEEK_POSITION, tracks_pos, 8),
                    ]),
                ),
            )
        };
        let tracks_pos = (seek_head(0).len() + cluster.len()) as u64;
        let segment = elem(
            id::SEGMENT,
            &concat(&[seek_head(tracks_pos), cluster, tracks]),
        );
        let file = concat(&[ebml_header("matroska"), segment]);
        let info = parse_matroska(&file).unwrap();
        assert!(info.seek_head_present);
        assert_eq!(info.tracks.len(), 1);
        assert_eq!(info.tracks[0].codec_label(), "FLAC");
        assert_eq!(info.tracks[0].audio.unwrap().bit_depth, Some(16));
        assert_eq!(info.first_cluster_timestamp_secs, Some(1.0));
    }

    #[test]
    fn head_window_clamps_segment_and_cluster() {
        // A head window cut inside the Cluster payload still
        // yields the metadata in front of it.
        let file = sample_mkv();
        let cut = file.len() - 3;
        let info = parse_matroska(&file[..cut]).unwrap();
        assert_eq!(info.tracks.len(), 5);
        assert_eq!(info.duration_secs, Some(5400.0));
    }

    #[test]
    fn malformed_inputs_error_never_panic() {
        assert!(parse_matroska(b"").is_err());
        assert!(parse_matroska(b"not ebml at all").is_err());
        assert!(parse_matroska(&EBML_MAGIC).is_err());
        assert!(parse_matroska(b"\x1a\x45\xdf\xa3rest").is_err());

        // Wrong / missing DocType.
        let bad_doctype = concat(&[ebml_header("avi"), elem(id::SEGMENT, &[])]);
        match parse_matroska(&bad_doctype) {
            Err(MatroskaError::Unsupported(m)) => assert!(m.contains("avi"), "{m}"),
            other => panic!("expected Unsupported, got {other:?}"),
        }
        let no_doctype = concat(&[
            elem(id::EBML, &uint_elem(0x4286, 1)),
            elem(id::SEGMENT, &[]),
        ]);
        assert!(parse_matroska(&no_doctype).is_err());

        // TimestampScale zero.
        let zero_scale = concat(&[
            ebml_header("matroska"),
            elem(
                id::SEGMENT,
                &elem(id::INFO, &uint_elem(id::TIMESTAMP_SCALE, 0)),
            ),
        ]);
        assert!(parse_matroska(&zero_scale).is_err());

        // Info claiming far more bytes than the buffer holds.
        let oversized_info = concat(&[
            ebml_header("matroska"),
            elem(
                id::SEGMENT,
                &elem_raw_size(id::INFO, &size_bytes(1_000_000), &[0u8; 8]),
            ),
        ]);
        assert!(parse_matroska(&oversized_info).is_err());

        // Unknown-size Info is not legal EBML for Matroska.
        let unknown_info = concat(&[
            ebml_header("matroska"),
            elem(id::SEGMENT, &elem_raw_size(id::INFO, &[0xFF], &[0u8; 4])),
        ]);
        assert!(parse_matroska(&unknown_info).is_err());

        // Oversized string (past the cap) inside Info.
        let big_title = concat(&[
            ebml_header("matroska"),
            elem(
                id::SEGMENT,
                &elem(id::INFO, &elem(id::TITLE, &vec![b'x'; 70_000])),
            ),
        ]);
        assert!(parse_matroska(&big_title).is_err());

        // Uint wider than 8 bytes.
        let wide_uint = concat(&[
            ebml_header("matroska"),
            elem(
                id::SEGMENT,
                &elem(id::INFO, &elem(id::TIMESTAMP_SCALE, &[1u8; 9])),
            ),
        ]);
        assert!(parse_matroska(&wide_uint).is_err());

        // TrackEntry claiming past the Tracks parent.
        let lying_entry = concat(&[
            ebml_header("matroska"),
            elem(
                id::SEGMENT,
                &elem(
                    id::TRACKS,
                    &elem_raw_size(id::TRACK_ENTRY, &size_bytes(9999), &[0u8; 4]),
                ),
            ),
        ]);
        assert!(parse_matroska(&lying_entry).is_err());

        // Truncation inside Tracks (metadata) is an error.
        let file = sample_mkv();
        assert!(parse_matroska(&file[..file.len() / 2]).is_err());
        assert!(parse_matroska(&file[..10]).is_err());
    }

    #[test]
    fn every_prefix_and_garbage_buffer_is_safe() {
        let file = sample_mkv();
        for cut in 0..=file.len() {
            // Must return Ok or Err, never panic.
            let _ = parse_matroska(&file[..cut]);
        }
        // Deterministic pseudo-random garbage after the magic.
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        };
        for len in [16usize, 64, 256, 4096] {
            for _ in 0..64 {
                let mut buf = EBML_MAGIC.to_vec();
                buf.extend((0..len).map(|_| next()));
                let _ = parse_matroska(&buf);
            }
        }
        // Single-byte corruption sweep over the valid file.
        for pos in 0..file.len() {
            let mut corrupted = file.clone();
            corrupted[pos] ^= 0xFF;
            let _ = parse_matroska(&corrupted);
        }
    }

    #[test]
    fn codec_labels() {
        assert_eq!(codec_label("V_MPEG4/ISO/AVC"), "H.264");
        assert_eq!(codec_label("A_MPEG/L3"), "MP3");
        assert_eq!(codec_label("S_HDMV/PGS"), "PGS subtitles");
        assert_eq!(codec_label("V_CUSTOM/XYZ"), "V_CUSTOM/XYZ");
        assert_eq!(codec_label(""), "unknown codec");
        assert!(looks_like_ebml(&sample_mkv()));
        assert!(!looks_like_ebml(b"RIFF....AVI "));
    }
}
