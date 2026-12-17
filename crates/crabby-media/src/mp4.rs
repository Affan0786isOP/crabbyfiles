//! MP4/M4A (ISO-BMFF / QuickTime) container probe, pure Rust.
//!
//! What is real here: a defensive box walk of the metadata
//! level of an MP4/M4A/MOV file — `ftyp`/`styp` major/minor/
//! compatible brands, `moov/mvhd` timescale + duration,
//! per-track `trak/tkhd/mdia/mdhd/hdlr/minf/stbl/stsd`
//! (handler kind, track id, language, enabled/alternate-group,
//! display size, edit list, sample-table counts), sample
//! entries (`avc1`/`hvc1` dimensions + `avcC`/`hvcC` profile,
//! `mp4a` channels/sample-rate with the `esds` descriptor walk
//! resolving the real AAC object type / rate / channel count,
//! `alac`, `fLaC`, `Opus`, text/subtitle entries such as
//! `tx3g`/`stpp`/`wvtt`), `udta/meta/ilst` iTunes-style
//! metadata (title/artist/album/genre/date/track/disc/cover
//! art and friends, plus `----` freeform atoms), Nero `chpl`
//! chapters, fragmented (`moof`/`mvex`) detection, and
//! faststart-vs-moov-at-end layout from the `moov`/`mdat`
//! offsets. [`probe_mp4_path`] seek-walks the top-level boxes
//! so a non-faststart file whose `moov` sits past any head
//! window still probes without reading the media payload.
//!
//! What is not: no enclosed codec is decoded here. AAC/ALAC
//! (and H.264/HEVC video, timed-text cue payloads) stay honest
//! stubs named by the probe; [`crate::video`] indexes MP4
//! samples and decodes only Motion JPEG / raw video and
//! MP3-in-MP4 audio, and [`crate::decoder`] reports MP4/M4A
//! audio as indexed-only with the probed codec/rate/channels.
//! QuickTime chapter *tracks* are reported (via `tref/chap`)
//! but their title samples are not extracted; `chpl` titles
//! are.
//!
//! Robustness rules, same spirit as [`crate::matroska`]:
//! every read is bounds-checked, box sizes are validated
//! against their parent (a child claiming bytes past its
//! parent is refused, never half-parsed), counts in sample
//! tables must fit their box, descriptor lengths must fit
//! the `esds`, caps bound tracks/chapters/metadata/cover
//! art, and malformed input returns an error — never a
//! panic, never a giant allocation. The one clamp: a
//! top-level `mdat`/`moof`/`free` box extending past the
//! buffer is clamped and flagged `truncated`, so a
//! head-window probe of a faststart file still yields its
//! metadata; a truncated `moov` is an error, and a buffer
//! with no `moov` at all says so (it may sit past the
//! window in a non-faststart file).

use std::fmt;
use std::path::Path;

/// Hard caps so a corrupt header cannot force unbounded work.
const MAX_TRACKS: usize = 1024;
const MAX_CHAPTERS: usize = 10_000;
const MAX_METADATA_ITEMS: usize = 4096;
const MAX_CUSTOM_ITEMS: usize = 256;
const MAX_BRANDS: usize = 256;
const MAX_BOXES_PER_PARENT: usize = 100_000;
const MAX_TOP_LEVEL_BOXES: usize = 100_000;
const MAX_COVER_BYTES: usize = 4 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 1024 * 1024;
/// `moov` read cap for [`probe_mp4_path`]; sample tables for a
/// feature film are far below this.
const MAX_MOOV_BYTES: u64 = 128 * 1024 * 1024;
const MAX_FTYP_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mp4Error {
    /// Corrupt/truncated input.
    Invalid(String),
    /// Recognized boxes, but not an MP4/M4A/MOV document.
    Unsupported(String),
    /// The file could not be read ([`probe_mp4_path`] only).
    Io(String),
}

impl fmt::Display for Mp4Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Mp4Error::Invalid(m) => write!(f, "invalid MP4/M4A: {m}"),
            Mp4Error::Unsupported(m) => write!(f, "unsupported: {m}"),
            Mp4Error::Io(m) => write!(f, "read error: {m}"),
        }
    }
}
impl std::error::Error for Mp4Error {}

type Result<T> = std::result::Result<T, Mp4Error>;

fn invalid<T>(msg: impl Into<String>) -> Result<T> {
    Err(Mp4Error::Invalid(msg.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    /// Timed text that may be subtitles or chapter titles.
    Text,
    Subtitle,
    Hint,
    Metadata,
    Chapter,
    Other,
}

impl TrackKind {
    pub fn label(self) -> &'static str {
        match self {
            TrackKind::Video => "video",
            TrackKind::Audio => "audio",
            TrackKind::Text => "text",
            TrackKind::Subtitle => "subtitle",
            TrackKind::Hint => "hint",
            TrackKind::Metadata => "metadata",
            TrackKind::Chapter => "chapter",
            TrackKind::Other => "unknown",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoTrackInfo {
    pub width: u32,
    pub height: u32,
    pub depth_bits: u16,
    pub frame_count: u16,
    pub compressor_name: Option<String>,
    /// Pixel aspect ratio from `pasp`, when present and not 1:1.
    pub pixel_aspect: Option<(u32, u32)>,
    /// `colr` nclx (primaries, transfer, matrix, full-range).
    pub color: Option<(u16, u16, u16, bool)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioTrackInfo {
    /// Resolved channel count: `esds`/`alac`/`dOps` win over
    /// the sample-entry placeholder when present.
    pub channels: u16,
    /// Resolved sample rate in Hz (same precedence as above).
    pub sample_rate: u32,
    pub sample_size_bits: u16,
    /// Raw AudioSampleEntry fields, before `esds` resolution.
    pub entry_channels: u16,
    pub entry_sample_rate: u32,
    /// QuickTime sound description version (0 = ISO entry).
    pub entry_version: u16,
}

/// The `esds` elementary-stream descriptor, resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct EsdsInfo {
    /// DecoderConfigDescriptor objectTypeIndication
    /// (0x40 = MPEG-4 Audio, 0x21 = AVC, 0xA5 = AC-3, ...).
    pub object_type: Option<u8>,
    /// DecoderConfigDescriptor streamType (5 = audio,
    /// 4 = visual), already shifted down.
    pub stream_type: Option<u8>,
    pub max_bitrate: Option<u32>,
    pub avg_bitrate: Option<u32>,
    /// AudioSpecificConfig audioObjectType (2 = AAC LC,
    /// 5 = SBR/HE-AAC, 29 = PS/HE-AAC v2, ...).
    pub audio_object_type: Option<u16>,
    /// Core object type behind an SBR/PS wrapper, when present.
    pub core_audio_object_type: Option<u16>,
    /// AudioSpecificConfig sampling frequency (the output
    /// rate for HE-AAC), when declared.
    pub sampling_frequency: Option<u32>,
    /// AudioSpecificConfig channel count (channelConfiguration
    /// 7 resolves to 8); `None` when configuration 0 leaves
    /// it to a program config element we do not parse.
    pub channels: Option<u16>,
}

impl EsdsInfo {
    /// Friendly codec name from the object types, e.g.
    /// `AAC LC`, `HE-AAC`, `MP3`, `AC-3`.
    pub fn codec_label(&self) -> Option<String> {
        if let Some(aot) = self.audio_object_type {
            let label = match aot {
                1 => "AAC Main",
                2 => "AAC LC",
                3 => "AAC SSR",
                4 => "AAC LTP",
                5 => "HE-AAC",
                6 => "AAC Scalable",
                7 => "TwinVQ",
                17 => "ER AAC LC",
                19 => "ER AAC LTP",
                20 => "ER AAC Scalable",
                21 => "ER TwinVQ",
                22 => "ER BSAC",
                23 => "ER AAC LD",
                29 => "HE-AAC v2",
                32 => "MP3",
                33 => "MP2",
                34 => "MP1",
                _ => return Some(format!("MPEG-4 audio (object type {aot})")),
            };
            return Some(label.to_string());
        }
        let label = match self.object_type? {
            0x40 | 0x67 => "AAC",
            0x69 | 0x6B => "MP3",
            0x20 => "MPEG-4 Part 2",
            0x21 => "H.264",
            0x23 => "HEVC/H.265",
            0xA5 => "AC-3",
            0xA6 => "E-AC-3",
            0xA9 => "DTS",
            0xE1 => "WMA",
            other => return Some(format!("MPEG-4 stream (object type 0x{other:02X})")),
        };
        Some(label.to_string())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mp4Track {
    pub id: u32,
    pub kind: TrackKind,
    /// Raw `hdlr` handler type, e.g. `vide`, `soun`, `tx3g`
    /// handlers aside this is usually `text`/`sbtl`.
    pub handler: String,
    /// Track name from `trak/udta/name` or a non-generic
    /// `hdlr` name; generic handler names are suppressed.
    pub name: Option<String>,
    /// ISO 639-2/T code from `mdhd` (`eng`, `und`, ...).
    pub language: String,
    /// BCP-47 tag from `elng`, when present.
    pub extended_language: Option<String>,
    pub enabled: bool,
    pub in_movie: bool,
    pub layer: i16,
    pub alternate_group: i16,
    /// `tkhd` display size (16.16 fixed point resolved).
    pub display_width: f64,
    pub display_height: f64,
    /// Media timescale (units per second) and duration.
    pub timescale: u32,
    pub duration_ticks: u64,
    pub duration_secs: Option<f64>,
    /// `tkhd` duration in movie-timescale units (presentation
    /// duration, edit list included).
    pub tkhd_duration_ticks: u64,
    /// First edit-list entry's media_time (start offset in
    /// media timescale units; -1 = empty edit), when present.
    pub edit_media_time: Option<i64>,
    /// First `stsd` sample-entry type, e.g. `avc1`, `mp4a`.
    pub sample_entry: String,
    pub sample_entry_count: u32,
    /// Human codec label (`H.264`, `AAC LC`, `ALAC`, ...),
    /// falling back to the raw entry type.
    pub codec_label: String,
    /// Codec profile detail from `avcC`/`hvcC`, e.g.
    /// `High profile, level 4.0`.
    pub codec_profile: Option<String>,
    pub video: Option<VideoTrackInfo>,
    pub audio: Option<AudioTrackInfo>,
    pub esds: Option<EsdsInfo>,
    pub max_bitrate: Option<u32>,
    pub avg_bitrate: Option<u32>,
    /// Sample-table summary (probe level; samples themselves
    /// are indexed by [`crate::video`] for video files).
    pub sample_count: u64,
    pub total_sample_bytes: u64,
    pub chunk_count: u64,
    /// `stss` sync-sample count; `None` = every sample is a
    /// sync sample (the box is absent).
    pub keyframe_count: Option<u64>,
    /// Track ids this track's `tref/chap` references (a
    /// QuickTime chapter track points at its movie track).
    pub chapter_track_ids: Vec<u32>,
}

impl Mp4Track {
    /// Frames per second implied by sample count over media
    /// duration, when both are known and plausible.
    pub fn fps(&self) -> Option<f64> {
        let secs = self.duration_secs?;
        if secs <= 0.0 || self.sample_count == 0 {
            return None;
        }
        let fps = self.sample_count as f64 / secs;
        (fps.is_finite() && fps > 0.0 && fps <= 1000.0).then_some(fps)
    }

    /// Average bitrate implied by the sample table.
    pub fn bitrate_bps(&self) -> Option<f64> {
        let secs = self.duration_secs?;
        if secs <= 0.0 || self.total_sample_bytes == 0 {
            return None;
        }
        Some(self.total_sample_bytes as f64 * 8.0 / secs)
    }

    /// True for text/subtitle tracks a player would list in
    /// a subtitle menu (cue payloads are not extracted).
    pub fn is_subtitle(&self) -> bool {
        self.kind == TrackKind::Subtitle
            || (self.kind == TrackKind::Text
                && matches!(
                    self.sample_entry.as_str(),
                    "tx3g" | "text" | "stpp" | "wvtt" | "sbtl" | "subt" | "clcp"
                ))
    }

    /// One-line description for probe output and the UI, e.g.
    /// `Track 2: audio AAC LC (mp4a), 44100 Hz, 2 ch, eng`.
    pub fn describe(&self) -> String {
        let mut out = format!(
            "Track {}: {} {}",
            self.id,
            self.kind.label(),
            self.codec_label
        );
        if !self.sample_entry.is_empty() && self.codec_label != self.sample_entry {
            out.push_str(&format!(" ({})", self.sample_entry));
        }
        match self.kind {
            TrackKind::Video => {
                if let Some(v) = &self.video {
                    if v.width > 0 && v.height > 0 {
                        out.push_str(&format!(", {}x{}", v.width, v.height));
                    }
                }
                if let Some(fps) = self.fps() {
                    out.push_str(&format!(", {fps:.2} fps"));
                }
            }
            TrackKind::Audio => {
                if let Some(a) = &self.audio {
                    if a.sample_rate > 0 {
                        out.push_str(&format!(", {} Hz", a.sample_rate));
                    }
                    if a.channels > 0 {
                        out.push_str(&format!(", {} ch", a.channels));
                    }
                }
            }
            _ => {}
        }
        if let Some(profile) = &self.codec_profile {
            out.push_str(&format!(", {profile}"));
        }
        if let Some(bps) = self.bitrate_bps() {
            if bps >= 1_000_000.0 {
                out.push_str(&format!(", {:.1} Mb/s", bps / 1_000_000.0));
            } else if bps >= 1_000.0 {
                out.push_str(&format!(", {:.0} kb/s", bps / 1_000.0));
            }
        }
        let lang = self
            .extended_language
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.language);
        if !lang.is_empty() && lang != "und" && self.kind != TrackKind::Video {
            out.push_str(&format!(", {lang}"));
        }
        if let Some(name) = self.name.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(", \"{name}\""));
        }
        if !self.enabled {
            out.push_str(", disabled");
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mp4Cover {
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// iTunes-style `ilst` metadata (plus QuickTime `udta`
/// atoms). Empty/absent fields stay `None`, never invented.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mp4Metadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    /// Raw `gnre` genre id (ID3v1 index + 1), when present.
    pub genre_id: Option<u16>,
    /// Raw `©day` date string, e.g. `1959-08-17`.
    pub date: Option<String>,
    pub track_number: Option<u32>,
    pub track_total: Option<u32>,
    pub disc_number: Option<u32>,
    pub disc_total: Option<u32>,
    pub composer: Option<String>,
    pub encoder: Option<String>,
    pub comment: Option<String>,
    pub description: Option<String>,
    pub lyrics: Option<String>,
    pub copyright: Option<String>,
    pub grouping: Option<String>,
    pub bpm: Option<u32>,
    pub compilation: Option<bool>,
    pub cover: Option<Mp4Cover>,
    /// `----` freeform atoms and unknown text atoms, as
    /// (key, value) in file order. Freeform keys read
    /// `mean/name`, e.g. `com.apple.iTunes/iTunSMPB`.
    pub custom: Vec<(String, String)>,
}

impl Mp4Metadata {
    /// Four-digit year parsed from the date string.
    pub fn year(&self) -> Option<u32> {
        let date = self.date.as_deref()?;
        date.get(..4)
            .filter(|y| y.chars().all(|c| c.is_ascii_digit()))
            .and_then(|y| y.parse().ok())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mp4Chapter {
    pub title: Option<String>,
    /// Start time in seconds (`chpl` stores 100 ns units).
    pub start_secs: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mp4Info {
    /// `ftyp` major brand (`isom`, `M4A `, `qt  `, ...);
    /// `None` for brand-less QuickTime files.
    pub major_brand: Option<String>,
    pub minor_version: Option<u32>,
    pub compatible_brands: Vec<String>,
    /// A `moof` box or `mvex` was present (fragmented MP4).
    pub fragmented: bool,
    /// `Some(true)` when `moov` precedes the first `mdat`
    /// (faststart / web-optimized), `Some(false)` when it
    /// follows it (moov at end), `None` without an `mdat`.
    pub faststart: Option<bool>,
    pub moov_offset: u64,
    pub mdat_offset: Option<u64>,
    /// Movie timescale (units per second) from `mvhd`.
    pub movie_timescale: u32,
    pub duration_ticks: u64,
    /// `mvhd` duration, or the longest track duration when
    /// the movie header carries none (fragmented files).
    pub duration_secs: Option<f64>,
    /// `mvhd` creation time, raw seconds since 1904-01-01.
    pub creation_time: Option<u64>,
    pub next_track_id: Option<u32>,
    pub tracks: Vec<Mp4Track>,
    pub metadata: Mp4Metadata,
    pub chapters: Vec<Mp4Chapter>,
    /// The buffer/file ended inside a top-level payload box
    /// (`mdat`/`moof`/...); metadata is complete, media
    /// payload may not be.
    pub truncated: bool,
    /// Non-fatal oddities worth surfacing (zero timescale,
    /// oversized cover skipped, multiple sample entries...).
    pub warnings: Vec<String>,
}

impl Mp4Info {
    pub fn first_video_track(&self) -> Option<&Mp4Track> {
        self.tracks.iter().find(|t| t.kind == TrackKind::Video)
    }
    pub fn first_audio_track(&self) -> Option<&Mp4Track> {
        self.tracks.iter().find(|t| t.kind == TrackKind::Audio)
    }
    pub fn subtitle_tracks(&self) -> impl Iterator<Item = &Mp4Track> {
        self.tracks.iter().filter(|t| t.is_subtitle())
    }
    pub fn is_audio_only(&self) -> bool {
        self.first_video_track().is_none() && self.first_audio_track().is_some()
    }

    /// Container label from the major brand, e.g. `M4A`,
    /// `MP4`, `QuickTime movie`.
    pub fn container_label(&self) -> String {
        match self.major_brand.as_deref().map(str::trim_end) {
            Some("M4A") => "M4A".to_string(),
            Some("M4B") => "M4B audiobook".to_string(),
            Some("M4P") => "M4P (protected)".to_string(),
            Some("M4V") => "M4V".to_string(),
            Some("qt") => "QuickTime movie".to_string(),
            Some("dash") => "DASH MP4".to_string(),
            Some("3gp4" | "3gp5" | "3gp6" | "3gpp") => "3GP".to_string(),
            Some(_) => "MP4".to_string(),
            None => "QuickTime movie".to_string(),
        }
    }

    /// Probe/UI summary lines: container + layout + duration,
    /// metadata, one line per track, chapter count. The
    /// caller adds the honest decode-status line.
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let mut head = self.container_label();
        if let Some(brand) = &self.major_brand {
            head.push_str(&format!(" ({})", brand.trim_end()));
            if !self.compatible_brands.is_empty() {
                let compat: Vec<&str> = self
                    .compatible_brands
                    .iter()
                    .map(|b| b.trim_end())
                    .collect();
                head.push_str(&format!(" [{}]", compat.join(" ")));
            }
        }
        match self.duration_secs {
            Some(secs) => head.push_str(&format!(", duration {}", format_hms(secs))),
            None => head.push_str(", duration unknown"),
        }
        head.push_str(&format!(", {} track(s)", self.tracks.len()));
        match self.faststart {
            Some(true) => head.push_str(", faststart (moov before mdat)"),
            Some(false) => head.push_str(", moov at end"),
            None => {}
        }
        if self.fragmented {
            head.push_str(", fragmented");
        }
        if self.truncated {
            head.push_str(", truncated payload");
        }
        lines.push(head);
        let meta = &self.metadata;
        if meta.title.is_some() || meta.artist.is_some() || meta.album.is_some() {
            let mut line = String::new();
            if let Some(title) = &meta.title {
                line.push_str(&format!("\"{title}\""));
            }
            if let Some(artist) = meta.artist.as_ref().or(meta.album_artist.as_ref()) {
                if !line.is_empty() {
                    line.push_str(" - ");
                }
                line.push_str(artist);
            }
            if let Some(album) = &meta.album {
                line.push_str(&format!(" ({album})"));
            }
            if let Some(year) = meta.year() {
                line.push_str(&format!(", {year}"));
            }
            if let Some(genre) = &meta.genre {
                line.push_str(&format!(", {genre}"));
            }
            lines.push(line);
        }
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

/// Friendly label for a sample-entry type. `mp4a` resolves
/// through its `esds` when present; unknown entries are
/// returned as-is.
pub fn codec_label(entry: &str, esds: Option<&EsdsInfo>) -> String {
    if entry == "mp4a" {
        if let Some(label) = esds.and_then(|e| e.codec_label()) {
            return label;
        }
        return "MPEG-4 audio".to_string();
    }
    let label = match entry {
        "avc1" | "avc3" => "H.264",
        "hvc1" | "hev1" => "HEVC/H.265",
        "vp08" => "VP8",
        "vp09" => "VP9",
        "av01" => "AV1",
        "mp4v" => "MPEG-4 Part 2",
        "jpeg" | "mjpa" | "mjpb" | "AVRN" => "Motion JPEG",
        "png " => "PNG frames",
        "apch" | "apcn" | "apcs" | "apco" | "ap4h" => "Apple ProRes",
        "sowt" | "twos" | "in24" | "in32" | "fl32" | "fl64" | "lpcm" | "raw " => "PCM",
        "alac" => "ALAC",
        "fLaC" | "dfLa" => "FLAC",
        "Opus" => "Opus",
        "ac-3" => "AC-3",
        "ec-3" => "E-AC-3",
        "dtsh" | "dtsc" | "dtse" | "dtsl" => "DTS",
        ".mp3" | "mp3 " => "MP3",
        "samr" => "AMR-NB",
        "sawb" => "AMR-WB",
        "tx3g" => "3GPP timed text",
        "text" => "QuickTime text",
        "stpp" => "XML subtitles (TTML)",
        "wvtt" => "WebVTT subtitles",
        "sbtl" | "subt" => "Subtitles",
        "clcp" => "Closed captions",
        "meta" => "Timed metadata",
        "tmcd" => "Timecode",
        "" => "unknown codec",
        other => return other.to_string(),
    };
    label.to_string()
}

/// True when the leading bytes carry an `ftyp`/`styp` box
/// (the ISOBMFF brand box). Brand-less QuickTime files
/// return false here but still parse via [`parse_mp4`].
pub fn looks_like_isobmff(head: &[u8]) -> bool {
    head.len() >= 8 && (&head[4..8] == b"ftyp" || &head[4..8] == b"styp")
}

// ------------------------------------------------------------------
// Box primitives
// ------------------------------------------------------------------

fn be16(data: &[u8], off: usize) -> Option<u16> {
    let b = data.get(off..off + 2)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}
fn be32(data: &[u8], off: usize) -> Option<u32> {
    let b = data.get(off..off + 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}
fn be64(data: &[u8], off: usize) -> Option<u64> {
    let b = data.get(off..off + 8)?;
    Some(u64::from_be_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}
fn i16be(data: &[u8], off: usize) -> Option<i16> {
    be16(data, off).map(|v| v as i16)
}

/// Fourcc as text: printable ASCII kept, the iTunes `©`
/// (0xA9) rendered, anything else dotted.
fn fourcc_text(b: &[u8; 4]) -> String {
    b.iter()
        .map(|&c| match c {
            0xA9 => '©',
            0x20..=0x7E => c as char,
            _ => '.',
        })
        .collect()
}

/// One box header inside a parent payload slice.
struct BoxHeader {
    typ: [u8; 4],
    body_start: usize,
    body_end: usize,
}

/// Parse the header at `pos` in `data` (a parent payload).
/// `Ok(None)` at a clean end (including zero padding).
/// The claimed end is *not* checked against `data.len()`
/// here; callers decide clamp-vs-refuse.
fn read_header(data: &[u8], pos: usize, ctx: &str) -> Result<Option<(BoxHeader, u64)>> {
    let remaining = data.len().saturating_sub(pos);
    if remaining == 0 {
        return Ok(None);
    }
    if remaining < 8 {
        if data[pos..].iter().all(|b| *b == 0) {
            return Ok(None);
        }
        return invalid(format!(
            "{ctx}: {remaining} trailing byte(s), no box header"
        ));
    }
    let size32 = be32(data, pos).unwrap_or(0) as u64;
    let typ = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
    let mut header_len = 8usize;
    let size = if size32 == 1 {
        if remaining < 16 {
            return invalid(format!(
                "{ctx}: truncated largesize header for '{}'",
                fourcc_text(&typ)
            ));
        }
        header_len = 16;
        be64(data, pos + 8).unwrap_or(0)
    } else if size32 == 0 {
        // Extends to the end of the parent.
        remaining as u64
    } else {
        size32
    };
    if &typ == b"uuid" {
        header_len += 16;
    }
    if size < header_len as u64 {
        return invalid(format!(
            "{ctx}: box '{}' size {size} smaller than its {header_len}-byte header",
            fourcc_text(&typ)
        ));
    }
    let end = (pos as u64).checked_add(size).ok_or_else(|| {
        Mp4Error::Invalid(format!("{ctx}: box '{}' size overflows", fourcc_text(&typ)))
    })?;
    Ok(Some((
        BoxHeader {
            typ,
            body_start: pos + header_len,
            body_end: end.min(usize::MAX as u64) as usize,
        },
        end,
    )))
}

/// Iterate child boxes of a parent payload, refusing any
/// child that claims bytes past the parent.
fn for_each_child<'a>(
    data: &'a [u8],
    ctx: &str,
    f: &mut impl FnMut(&[u8; 4], &'a [u8]) -> Result<()>,
) -> Result<()> {
    let mut pos = 0usize;
    let mut count = 0usize;
    while let Some((header, end)) = read_header(data, pos, ctx)? {
        count += 1;
        if count > MAX_BOXES_PER_PARENT {
            return invalid(format!("{ctx}: more than {MAX_BOXES_PER_PARENT} boxes"));
        }
        if end > data.len() as u64 {
            return invalid(format!(
                "{ctx}: box '{}' at {pos} claims {} bytes, parent has {}",
                fourcc_text(&header.typ),
                end - pos as u64,
                data.len() - pos
            ));
        }
        let body = &data[header.body_start..header.body_end];
        f(&header.typ, body)?;
        pos = header.body_end;
    }
    Ok(())
}

fn need(body: &[u8], n: usize, ctx: &str) -> Result<()> {
    if body.len() < n {
        return invalid(format!(
            "{ctx}: box body {} byte(s), need at least {n}",
            body.len()
        ));
    }
    Ok(())
}

fn full_box_version(body: &[u8], ctx: &str) -> Result<u8> {
    need(body, 4, ctx)?;
    Ok(body[0])
}

// ------------------------------------------------------------------
// Top level
// ------------------------------------------------------------------

struct TopLevel<'a> {
    ftyp: Option<&'a [u8]>,
    moov: &'a [u8],
    moov_offset: u64,
    mdat_offset: Option<u64>,
    fragmented: bool,
    truncated: bool,
}

/// Parse a complete file image (or a head window whose
/// `moov` is complete, e.g. faststart).
pub fn parse_mp4(data: &[u8]) -> Result<Mp4Info> {
    if data.len() < 8 {
        return invalid("file too short for a box header");
    }
    let mut ftyp: Option<&[u8]> = None;
    let mut moov: Option<(&[u8], u64)> = None;
    let mut mdat_offset: Option<u64> = None;
    let mut fragmented = false;
    let mut truncated = false;
    let mut pos = 0usize;
    let mut first = true;
    let mut count = 0usize;
    while let Some((header, end)) = read_header(data, pos, "top level")? {
        count += 1;
        if count > MAX_TOP_LEVEL_BOXES {
            return invalid(format!("top level: more than {MAX_TOP_LEVEL_BOXES} boxes"));
        }
        if first
            && !matches!(
                &header.typ,
                b"ftyp" | b"styp" | b"moov" | b"mdat" | b"free" | b"skip" | b"wide" | b"pnot"
            )
        {
            return Err(Mp4Error::Unsupported(format!(
                "not an MP4/M4A/MOV file (first box '{}')",
                fourcc_text(&header.typ)
            )));
        }
        first = false;
        if end > data.len() as u64 {
            match &header.typ {
                // Payload boxes may run past a head window;
                // clamp and flag. Metadata boxes may not.
                b"mdat" | b"moof" | b"free" | b"skip" | b"wide" => {
                    truncated = true;
                    if &header.typ == b"mdat" && mdat_offset.is_none() {
                        mdat_offset = Some(pos as u64);
                    }
                    if &header.typ == b"moof" {
                        fragmented = true;
                    }
                    break;
                }
                other => {
                    return invalid(format!(
                        "top level: box '{}' at {pos} truncated (claims {} bytes, {} available)",
                        fourcc_text(other),
                        end - pos as u64,
                        data.len() - pos
                    ));
                }
            }
        }
        let body = &data[header.body_start..header.body_end];
        match &header.typ {
            b"ftyp" | b"styp" => {
                if ftyp.is_some() {
                    return invalid("top level: duplicate ftyp box");
                }
                ftyp = Some(body);
            }
            b"moov" => {
                if moov.is_some() {
                    return invalid("top level: duplicate moov box");
                }
                moov = Some((body, pos as u64));
            }
            b"mdat" => {
                if mdat_offset.is_none() {
                    mdat_offset = Some(pos as u64);
                }
            }
            b"moof" => fragmented = true,
            _ => {}
        }
        pos = header.body_end;
    }
    let (moov_body, moov_offset) = moov.ok_or_else(|| {
        Mp4Error::Invalid(
            "no moov box found (non-faststart file probed from a head window?)".to_string(),
        )
    })?;
    assemble(TopLevel {
        ftyp,
        moov: moov_body,
        moov_offset,
        mdat_offset,
        fragmented,
        truncated,
    })
}

/// Probe a file on disk, seek-walking top-level boxes so a
/// moov-at-end file probes without reading the `mdat`
/// payload. Only `ftyp` and `moov` bodies are read.
pub fn probe_mp4_path(path: &Path) -> Result<Mp4Info> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file =
        std::fs::File::open(path).map_err(|e| Mp4Error::Io(format!("{}: {e}", path.display())))?;
    let file_len = file
        .metadata()
        .map_err(|e| Mp4Error::Io(format!("{}: {e}", path.display())))?
        .len();
    if file_len < 8 {
        return invalid("file too short for a box header");
    }
    let mut ftyp: Option<Vec<u8>> = None;
    let mut moov: Option<(Vec<u8>, u64)> = None;
    let mut mdat_offset: Option<u64> = None;
    let mut fragmented = false;
    let mut truncated = false;
    let mut pos: u64 = 0;
    let mut first = true;
    let mut count = 0usize;
    while pos < file_len {
        count += 1;
        if count > MAX_TOP_LEVEL_BOXES {
            return invalid(format!("top level: more than {MAX_TOP_LEVEL_BOXES} boxes"));
        }
        if file_len - pos < 8 {
            // Zero padding at EOF is tolerated; anything else
            // is a truncated header.
            let mut tail = vec![0u8; (file_len - pos) as usize];
            file.seek(SeekFrom::Start(pos))
                .and_then(|_| file.read_exact(&mut tail))
                .map_err(|e| Mp4Error::Io(format!("{}: {e}", path.display())))?;
            if tail.iter().all(|b| *b == 0) {
                break;
            }
            return invalid(format!(
                "top level: {} trailing byte(s), no box header",
                file_len - pos
            ));
        }
        let mut head = [0u8; 16];
        let head_len = ((file_len - pos).min(16)) as usize;
        file.seek(SeekFrom::Start(pos))
            .and_then(|_| file.read_exact(&mut head[..head_len]))
            .map_err(|e| Mp4Error::Io(format!("{}: {e}", path.display())))?;
        let size32 = be32(&head, 0).unwrap_or(0) as u64;
        let typ = [head[4], head[5], head[6], head[7]];
        let mut header_len: u64 = 8;
        let size = if size32 == 1 {
            if head_len < 16 {
                return invalid(format!(
                    "top level: truncated largesize header for '{}'",
                    fourcc_text(&typ)
                ));
            }
            header_len = 16;
            be64(&head, 8).unwrap_or(0)
        } else if size32 == 0 {
            file_len - pos
        } else {
            size32
        };
        if &typ == b"uuid" {
            header_len += 16;
        }
        if size < header_len {
            return invalid(format!(
                "top level: box '{}' size {size} smaller than its {header_len}-byte header",
                fourcc_text(&typ)
            ));
        }
        if first
            && !matches!(
                &typ,
                b"ftyp" | b"styp" | b"moov" | b"mdat" | b"free" | b"skip" | b"wide" | b"pnot"
            )
        {
            return Err(Mp4Error::Unsupported(format!(
                "not an MP4/M4A/MOV file (first box '{}')",
                fourcc_text(&typ)
            )));
        }
        first = false;
        let end = pos.checked_add(size).ok_or_else(|| {
            Mp4Error::Invalid(format!(
                "top level: box '{}' size overflows",
                fourcc_text(&typ)
            ))
        })?;
        if end > file_len {
            match &typ {
                b"mdat" | b"moof" | b"free" | b"skip" | b"wide" => {
                    truncated = true;
                    if &typ == b"mdat" && mdat_offset.is_none() {
                        mdat_offset = Some(pos);
                    }
                    if &typ == b"moof" {
                        fragmented = true;
                    }
                    break;
                }
                other => {
                    return invalid(format!(
                        "top level: box '{}' at {pos} truncated (claims {size} bytes, {} available)",
                        fourcc_text(other),
                        file_len - pos
                    ));
                }
            }
        }
        match &typ {
            b"ftyp" | b"styp" => {
                if ftyp.is_some() {
                    return invalid("top level: duplicate ftyp box");
                }
                let body_len = size - header_len;
                if body_len > MAX_FTYP_BYTES {
                    return invalid(format!("ftyp box implausibly large ({body_len} bytes)"));
                }
                let mut body = vec![0u8; body_len as usize];
                file.seek(SeekFrom::Start(pos + header_len))
                    .and_then(|_| file.read_exact(&mut body))
                    .map_err(|e| Mp4Error::Io(format!("{}: {e}", path.display())))?;
                ftyp = Some(body);
            }
            b"moov" => {
                if moov.is_some() {
                    return invalid("top level: duplicate moov box");
                }
                let body_len = size - header_len;
                if body_len > MAX_MOOV_BYTES {
                    return Err(Mp4Error::Unsupported(format!(
                        "moov box too large to probe ({body_len} bytes)"
                    )));
                }
                let mut body = vec![0u8; body_len as usize];
                file.seek(SeekFrom::Start(pos + header_len))
                    .and_then(|_| file.read_exact(&mut body))
                    .map_err(|e| Mp4Error::Io(format!("{}: {e}", path.display())))?;
                moov = Some((body, pos));
            }
            b"mdat" => {
                if mdat_offset.is_none() {
                    mdat_offset = Some(pos);
                }
            }
            b"moof" => fragmented = true,
            _ => {}
        }
        pos = end;
    }
    let (moov_body, moov_offset) =
        moov.ok_or_else(|| Mp4Error::Invalid("no moov box found in file".to_string()))?;
    assemble(TopLevel {
        ftyp: ftyp.as_deref(),
        moov: &moov_body,
        moov_offset,
        mdat_offset,
        fragmented,
        truncated,
    })
}

fn assemble(top: TopLevel) -> Result<Mp4Info> {
    let mut info = Mp4Info {
        major_brand: None,
        minor_version: None,
        compatible_brands: Vec::new(),
        fragmented: top.fragmented,
        faststart: top.mdat_offset.map(|mdat| top.moov_offset < mdat),
        moov_offset: top.moov_offset,
        mdat_offset: top.mdat_offset,
        movie_timescale: 0,
        duration_ticks: 0,
        duration_secs: None,
        creation_time: None,
        next_track_id: None,
        tracks: Vec::new(),
        metadata: Mp4Metadata::default(),
        chapters: Vec::new(),
        truncated: top.truncated,
        warnings: Vec::new(),
    };
    if let Some(ftyp) = top.ftyp {
        parse_ftyp(ftyp, &mut info)?;
    }
    parse_moov(top.moov, &mut info)?;
    if info.tracks.is_empty() {
        return invalid("moov declares no tracks");
    }
    // A track referenced by another track's tref/chap is a
    // QuickTime chapter track, not a subtitle track, even
    // though its handler/entry look like timed text.
    let chapter_ids: Vec<u32> = info
        .tracks
        .iter()
        .flat_map(|t| t.chapter_track_ids.iter().copied())
        .collect();
    for track in &mut info.tracks {
        if chapter_ids.contains(&track.id) {
            track.kind = TrackKind::Chapter;
        }
        if track.duration_secs.is_none()
            && info.movie_timescale > 0
            && track.tkhd_duration_ticks > 0
        {
            track.duration_secs =
                Some(track.tkhd_duration_ticks as f64 / info.movie_timescale as f64);
        }
    }
    // Playback duration is the longest track's presentation
    // duration; mvhd is the fallback (fragmented files) and
    // is cross-checked, since some muxers write a movie
    // duration that disagrees with every track.
    let track_max = info
        .tracks
        .iter()
        // Chapter tracks are metadata; their span must not
        // stretch the reported playback duration.
        .filter(|t| t.kind != TrackKind::Chapter)
        .filter_map(|t| {
            let presentation = if info.movie_timescale > 0 && t.tkhd_duration_ticks > 0 {
                Some(t.tkhd_duration_ticks as f64 / info.movie_timescale as f64)
            } else {
                None
            };
            presentation.or(t.duration_secs)
        })
        .fold(None, |acc: Option<f64>, d| {
            Some(acc.map_or(d, |a| a.max(d)))
        });
    let mvhd_secs = if info.movie_timescale > 0 && info.duration_ticks > 0 {
        Some(info.duration_ticks as f64 / info.movie_timescale as f64)
    } else {
        if info.movie_timescale == 0 && info.duration_ticks > 0 {
            info.warnings
                .push("mvhd timescale is zero; movie duration unknown".to_string());
        }
        None
    };
    match (track_max, mvhd_secs) {
        (Some(track), Some(mvhd)) => {
            if (track - mvhd).abs() > 1.0 {
                info.warnings.push(format!(
                    "mvhd duration {mvhd:.1}s differs from longest track {track:.1}s; using track duration"
                ));
            }
            info.duration_secs = Some(track);
        }
        (Some(track), None) => info.duration_secs = Some(track),
        (None, mvhd) => {
            info.duration_secs = mvhd;
            if info.duration_secs.is_none() && info.fragmented {
                info.warnings.push(
                    "fragmented file carries no movie/track duration; duration unknown".to_string(),
                );
            }
        }
    }
    Ok(info)
}

fn parse_ftyp(body: &[u8], info: &mut Mp4Info) -> Result<()> {
    need(body, 8, "ftyp")?;
    if (body.len() - 8) % 4 != 0 {
        return invalid(format!(
            "ftyp: compatible brands not a multiple of 4 ({} trailing bytes)",
            body.len() - 8
        ));
    }
    let brand = |off: usize| fourcc_text(&[body[off], body[off + 1], body[off + 2], body[off + 3]]);
    info.major_brand = Some(brand(0));
    info.minor_version = be32(body, 4);
    let count = (body.len() - 8) / 4;
    if count > MAX_BRANDS {
        return invalid(format!("ftyp: {count} compatible brands"));
    }
    info.compatible_brands = (0..count).map(|i| brand(8 + i * 4)).collect();
    Ok(())
}

// ------------------------------------------------------------------
// moov and below
// ------------------------------------------------------------------

fn parse_moov(body: &[u8], info: &mut Mp4Info) -> Result<()> {
    let mut saw_mvhd = false;
    for_each_child(body, "moov", &mut |typ, child| {
        match typ {
            b"mvhd" => {
                if saw_mvhd {
                    info.warnings.push("duplicate mvhd; first wins".to_string());
                } else {
                    saw_mvhd = true;
                    parse_mvhd(child, info)?;
                }
            }
            b"trak" => {
                if info.tracks.len() >= MAX_TRACKS {
                    return invalid(format!("moov: more than {MAX_TRACKS} tracks"));
                }
                let track = parse_trak(child, &mut info.warnings)?;
                info.tracks.push(track);
            }
            b"udta" => parse_udta(child, info)?,
            b"meta" => parse_meta(child, info)?,
            b"mvex" => info.fragmented = true,
            b"chpl" => parse_chpl(child, info)?,
            _ => {}
        }
        Ok(())
    })?;
    if !saw_mvhd {
        info.warnings.push("moov has no mvhd".to_string());
    }
    Ok(())
}

fn parse_mvhd(body: &[u8], info: &mut Mp4Info) -> Result<()> {
    let version = full_box_version(body, "mvhd")?;
    match version {
        0 => {
            need(body, 20, "mvhd")?;
            info.creation_time = be32(body, 4).map(|v| v as u64);
            info.movie_timescale = be32(body, 12).unwrap_or(0);
            info.duration_ticks = be32(body, 16).unwrap_or(0) as u64;
        }
        1 => {
            need(body, 32, "mvhd")?;
            info.creation_time = be64(body, 4);
            info.movie_timescale = be32(body, 20).unwrap_or(0);
            info.duration_ticks = be64(body, 24).unwrap_or(0);
        }
        other => return invalid(format!("mvhd: unsupported version {other}")),
    }
    // next_track_id is the final u32 of the full box.
    if body.len() >= 4 {
        info.next_track_id = be32(body, body.len() - 4);
    }
    Ok(())
}

fn blank_track() -> Mp4Track {
    Mp4Track {
        id: 0,
        kind: TrackKind::Other,
        handler: String::new(),
        name: None,
        language: String::new(),
        extended_language: None,
        enabled: true,
        in_movie: true,
        layer: 0,
        alternate_group: 0,
        display_width: 0.0,
        display_height: 0.0,
        timescale: 0,
        duration_ticks: 0,
        duration_secs: None,
        tkhd_duration_ticks: 0,
        edit_media_time: None,
        sample_entry: String::new(),
        sample_entry_count: 0,
        codec_label: String::new(),
        codec_profile: None,
        video: None,
        audio: None,
        esds: None,
        max_bitrate: None,
        avg_bitrate: None,
        sample_count: 0,
        total_sample_bytes: 0,
        chunk_count: 0,
        keyframe_count: None,
        chapter_track_ids: Vec::new(),
    }
}

fn parse_trak(body: &[u8], warnings: &mut Vec<String>) -> Result<Mp4Track> {
    let mut track = blank_track();
    let mut handler_name: Option<String> = None;
    for_each_child(body, "trak", &mut |typ, child| {
        match typ {
            b"tkhd" => parse_tkhd(child, &mut track)?,
            b"edts" => {
                for_each_child(child, "edts", &mut |typ, child| {
                    if typ == b"elst" {
                        parse_elst(child, &mut track)?;
                    }
                    Ok(())
                })?;
            }
            b"mdia" => parse_mdia(child, &mut track, &mut handler_name, warnings)?,
            b"tref" => {
                for_each_child(child, "tref", &mut |typ, child| {
                    if typ == b"chap" {
                        if child.len() % 4 != 0 {
                            return invalid("tref/chap: track ids not a multiple of 4");
                        }
                        for i in 0..child.len() / 4 {
                            if let Some(id) = be32(child, i * 4) {
                                track.chapter_track_ids.push(id);
                            }
                        }
                    }
                    Ok(())
                })?;
            }
            b"udta" => {
                for_each_child(child, "trak/udta", &mut |typ, child| {
                    if typ == b"name" {
                        track.name = qt_text(child).filter(|s| !s.is_empty());
                    }
                    Ok(())
                })?;
            }
            _ => {}
        }
        Ok(())
    })?;
    if track.name.is_none() {
        track.name = handler_name.filter(|n| !is_generic_handler_name(n));
    }
    track.kind = track_kind(&track.handler, &track.sample_entry);
    track.codec_label = codec_label(&track.sample_entry, track.esds.as_ref());
    if track.timescale > 0 && track.duration_ticks > 0 {
        track.duration_secs = Some(track.duration_ticks as f64 / track.timescale as f64);
    }
    Ok(track)
}

fn is_generic_handler_name(name: &str) -> bool {
    matches!(
        name,
        "VideoHandler"
            | "SoundHandler"
            | "SubtitleHandler"
            | "TextHandler"
            | "HintHandler"
            | "DataHandler"
            | "Alias Data Handler"
            | "Core Media Audio"
            | "Core Media Video"
            | "Core Media Text"
            | "Core Media Subtitle"
    ) || name.starts_with("ISO Media file produced by")
}

fn track_kind(handler: &str, entry: &str) -> TrackKind {
    match handler {
        "vide" => TrackKind::Video,
        "soun" => TrackKind::Audio,
        "sbtl" | "subt" => TrackKind::Subtitle,
        "text" => TrackKind::Text,
        "hint" => TrackKind::Hint,
        "meta" => TrackKind::Metadata,
        "chap" => TrackKind::Chapter,
        _ => match entry {
            "tx3g" | "text" | "stpp" | "wvtt" | "sbtl" | "subt" | "clcp" => TrackKind::Subtitle,
            _ => TrackKind::Other,
        },
    }
}

fn parse_tkhd(body: &[u8], track: &mut Mp4Track) -> Result<()> {
    let version = full_box_version(body, "tkhd")?;
    let flags = be32(body, 0).unwrap_or(0) & 0x00FF_FFFF;
    track.enabled = flags & 0x1 != 0;
    track.in_movie = flags & 0x2 != 0;
    let (id_off, dur_off, tail_off) = match version {
        0 => (12, 20, 32),
        1 => (20, 28, 44),
        other => return invalid(format!("tkhd: unsupported version {other}")),
    };
    need(body, tail_off + 8, "tkhd")?;
    track.id = be32(body, id_off).unwrap_or(0);
    track.tkhd_duration_ticks = if version == 1 {
        be64(body, dur_off).unwrap_or(0)
    } else {
        be32(body, dur_off).unwrap_or(0) as u64
    };
    // Reserved(8) precedes layer/alternate_group/volume.
    track.layer = i16be(body, tail_off).unwrap_or(0);
    track.alternate_group = i16be(body, tail_off + 2).unwrap_or(0);
    // Width/height are the last 8 bytes (16.16 fixed).
    if body.len() >= 8 {
        track.display_width = be32(body, body.len() - 8).unwrap_or(0) as f64 / 65536.0;
        track.display_height = be32(body, body.len() - 4).unwrap_or(0) as f64 / 65536.0;
    }
    Ok(())
}

fn parse_elst(body: &[u8], track: &mut Mp4Track) -> Result<()> {
    let version = full_box_version(body, "elst")?;
    need(body, 8, "elst")?;
    let count = be32(body, 4).unwrap_or(0) as usize;
    let entry_len = if version == 1 { 20 } else { 12 };
    if version > 1 {
        return invalid(format!("elst: unsupported version {version}"));
    }
    if 8 + count.saturating_mul(entry_len) > body.len() {
        return invalid(format!(
            "elst: {count} entries claim {} bytes, box has {}",
            8 + count * entry_len,
            body.len()
        ));
    }
    if count > 0 {
        track.edit_media_time = Some(if version == 1 {
            be64(body, 16).unwrap_or(0) as i64
        } else {
            be32(body, 12).unwrap_or(0) as i32 as i64
        });
    }
    Ok(())
}

fn parse_mdia(
    body: &[u8],
    track: &mut Mp4Track,
    handler_name: &mut Option<String>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    for_each_child(body, "mdia", &mut |typ, child| {
        match typ {
            b"mdhd" => parse_mdhd(child, track)?,
            b"hdlr" => {
                need(child, 12, "hdlr")?;
                track.handler = fourcc_text(&[child[8], child[9], child[10], child[11]]);
                if child.len() > 24 {
                    let raw = &child[24..];
                    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
                    let name = String::from_utf8_lossy(&raw[..end]).trim().to_string();
                    if !name.is_empty() {
                        *handler_name = Some(name);
                    }
                }
            }
            b"elng" => {
                full_box_version(child, "elng")?;
                let raw = &child[4..];
                let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
                let tag = String::from_utf8_lossy(&raw[..end]).trim().to_string();
                if !tag.is_empty() {
                    track.extended_language = Some(tag);
                }
            }
            b"minf" => {
                for_each_child(child, "minf", &mut |typ, child| {
                    if typ == b"stbl" {
                        parse_stbl(child, track, warnings)?;
                    }
                    Ok(())
                })?;
            }
            _ => {}
        }
        Ok(())
    })
}

fn parse_mdhd(body: &[u8], track: &mut Mp4Track) -> Result<()> {
    let version = full_box_version(body, "mdhd")?;
    let (ts_off, dur_off, lang_off) = match version {
        0 => (12, 16, 20),
        1 => (20, 24, 32),
        other => return invalid(format!("mdhd: unsupported version {other}")),
    };
    need(body, lang_off + 2, "mdhd")?;
    track.timescale = be32(body, ts_off).unwrap_or(0);
    track.duration_ticks = if version == 1 {
        be64(body, dur_off).unwrap_or(0)
    } else {
        be32(body, dur_off).unwrap_or(0) as u64
    };
    let packed = be16(body, lang_off).unwrap_or(0);
    if packed != 0 {
        let ch = |shift: u16| {
            let v = ((packed >> shift) & 0x1F) as u8;
            if v == 0 {
                '?'
            } else {
                (v + 0x60) as char
            }
        };
        track.language = [ch(10), ch(5), ch(0)].iter().collect();
    }
    Ok(())
}

/// Validate a counted table box: full-box header + count,
/// then `count` fixed-size entries must fit the body.
fn counted_entries(body: &[u8], entry_len: usize, ctx: &str) -> Result<u32> {
    full_box_version(body, ctx)?;
    need(body, 8, ctx)?;
    let count = be32(body, 4).unwrap_or(0);
    let claimed = 8u64 + count as u64 * entry_len as u64;
    if claimed > body.len() as u64 {
        return invalid(format!(
            "{ctx}: {count} entries claim {claimed} bytes, box has {}",
            body.len()
        ));
    }
    Ok(count)
}

fn parse_stbl(body: &[u8], track: &mut Mp4Track, warnings: &mut Vec<String>) -> Result<()> {
    for_each_child(body, "stbl", &mut |typ, child| {
        match typ {
            b"stsd" => parse_stsd(child, track, warnings)?,
            b"stts" => {
                counted_entries(child, 8, "stts")?;
            }
            b"ctts" => {
                counted_entries(child, 8, "ctts")?;
            }
            b"stsc" => {
                counted_entries(child, 12, "stsc")?;
            }
            b"stco" => {
                track.chunk_count = counted_entries(child, 4, "stco")? as u64;
            }
            b"co64" => {
                track.chunk_count = counted_entries(child, 8, "co64")? as u64;
            }
            b"stss" => {
                track.keyframe_count = Some(counted_entries(child, 4, "stss")? as u64);
            }
            b"stsz" => {
                full_box_version(child, "stsz")?;
                need(child, 12, "stsz")?;
                let sample_size = be32(child, 4).unwrap_or(0) as u64;
                let count = be32(child, 8).unwrap_or(0) as u64;
                track.sample_count = count;
                if sample_size > 0 {
                    track.total_sample_bytes = sample_size.checked_mul(count).ok_or_else(|| {
                        Mp4Error::Invalid("stsz: total sample bytes overflow".to_string())
                    })?;
                } else {
                    if 12 + count.saturating_mul(4) > child.len() as u64 {
                        return invalid(format!(
                            "stsz: {count} sizes claim {} bytes, box has {}",
                            12 + count * 4,
                            child.len()
                        ));
                    }
                    let mut total: u64 = 0;
                    for i in 0..count as usize {
                        total += be32(child, 12 + i * 4).unwrap_or(0) as u64;
                    }
                    track.total_sample_bytes = total;
                }
            }
            b"stz2" => {
                // Compact sample sizes: reserved(3) field_size(1)
                // count(4), then packed sizes.
                full_box_version(child, "stz2")?;
                need(child, 12, "stz2")?;
                let field_size = child[7];
                let count = be32(child, 8).unwrap_or(0) as u64;
                let bytes_needed = match field_size {
                    4 => count.div_ceil(2),
                    8 => count,
                    16 => count * 2,
                    other => return invalid(format!("stz2: bad field size {other}")),
                };
                if 12 + bytes_needed > child.len() as u64 {
                    return invalid(format!(
                        "stz2: {count} sizes claim {} bytes, box has {}",
                        12 + bytes_needed,
                        child.len()
                    ));
                }
                track.sample_count = count;
            }
            _ => {}
        }
        Ok(())
    })
}

// ------------------------------------------------------------------
// Sample entries
// ------------------------------------------------------------------

fn parse_stsd(body: &[u8], track: &mut Mp4Track, warnings: &mut Vec<String>) -> Result<()> {
    full_box_version(body, "stsd")?;
    need(body, 8, "stsd")?;
    let count = be32(body, 4).unwrap_or(0);
    track.sample_entry_count = count;
    if count == 0 {
        warnings.push(format!(
            "track {}: stsd declares no sample entries",
            track.id
        ));
        return Ok(());
    }
    if count > 1 {
        warnings.push(format!(
            "track {}: {count} sample entries; only the first is described",
            track.id
        ));
    }
    // Entries are boxes; validate every declared entry fits,
    // describe the first.
    let mut pos = 8usize;
    for i in 0..count {
        let Some((header, end)) = read_header(body, pos, "stsd")? else {
            return invalid(format!("stsd: declares {count} entries, found {i}"));
        };
        if end > body.len() as u64 {
            return invalid(format!(
                "stsd: entry '{}' claims {} bytes, box has {} left",
                fourcc_text(&header.typ),
                end - pos as u64,
                body.len() - pos
            ));
        }
        if i == 0 {
            track.sample_entry = fourcc_text(&header.typ);
            let entry_body = &body[header.body_start..header.body_end];
            parse_sample_entry(&header.typ, entry_body, track, warnings)?;
        }
        pos = header.body_end;
    }
    Ok(())
}

fn parse_sample_entry(
    typ: &[u8; 4],
    body: &[u8],
    track: &mut Mp4Track,
    warnings: &mut Vec<String>,
) -> Result<()> {
    // Every sample entry starts reserved(6) + data_reference(2).
    need(body, 8, "sample entry")?;
    let handler = track.handler.as_str();
    let is_visual = handler == "vide"
        || matches!(
            typ,
            b"avc1"
                | b"avc3"
                | b"hvc1"
                | b"hev1"
                | b"vp08"
                | b"vp09"
                | b"av01"
                | b"mp4v"
                | b"jpeg"
                | b"mjpa"
                | b"mjpb"
                | b"png "
        );
    let is_audio = handler == "soun"
        || matches!(
            typ,
            b"mp4a"
                | b"alac"
                | b"fLaC"
                | b"dfLa"
                | b"Opus"
                | b"ac-3"
                | b"ec-3"
                | b".mp3"
                | b"sowt"
                | b"twos"
                | b"in24"
                | b"in32"
                | b"fl32"
                | b"fl64"
        );
    if is_visual {
        parse_visual_entry(body, track)?;
    } else if is_audio {
        parse_audio_entry(typ, body, track, warnings)?;
    }
    // Text/subtitle/metadata entries carry codec-specific
    // structs we do not need beyond the entry type; their
    // child boxes (ftab etc.) are not validated further.
    Ok(())
}

fn parse_visual_entry(body: &[u8], track: &mut Mp4Track) -> Result<()> {
    // VisualSampleEntry fixed part is 78 bytes of body.
    need(body, 78, "visual sample entry")?;
    let width = be16(body, 24).unwrap_or(0) as u32;
    let height = be16(body, 26).unwrap_or(0) as u32;
    let frame_count = be16(body, 40).unwrap_or(0);
    let compressor_len = (body[42] as usize).min(31);
    let compressor = String::from_utf8_lossy(&body[43..43 + compressor_len])
        .trim()
        .to_string();
    let depth = be16(body, 74).unwrap_or(0);
    let mut video = VideoTrackInfo {
        width,
        height,
        depth_bits: depth,
        frame_count,
        compressor_name: (!compressor.is_empty()).then_some(compressor),
        pixel_aspect: None,
        color: None,
    };
    for_each_child(&body[78..], "visual sample entry", &mut |typ, child| {
        match typ {
            b"avcC" => {
                need(child, 4, "avcC")?;
                let profile = match child[1] {
                    66 => "Baseline",
                    77 => "Main",
                    88 => "Extended",
                    100 => "High",
                    110 => "High 10",
                    122 => "High 4:2:2",
                    244 => "High 4:4:4 Predictive",
                    44 => "CAVLC 4:4:4",
                    other => {
                        track.codec_profile = Some(format!(
                            "profile {other}, level {:.1}",
                            child[3] as f64 / 10.0
                        ));
                        return Ok(());
                    }
                };
                track.codec_profile = Some(format!(
                    "{profile} profile, level {:.1}",
                    child[3] as f64 / 10.0
                ));
            }
            b"hvcC" => {
                need(child, 13, "hvcC")?;
                let tier = if child[1] & 0x20 != 0 { "high" } else { "main" };
                let profile_idc = child[1] & 0x1F;
                let profile = match profile_idc {
                    1 => "Main".to_string(),
                    2 => "Main 10".to_string(),
                    3 => "Main Still Picture".to_string(),
                    other => format!("profile {other}"),
                };
                track.codec_profile = Some(format!(
                    "{profile} profile, {tier} tier, level {:.1}",
                    child[12] as f64 / 30.0
                ));
            }
            b"pasp" => {
                need(child, 8, "pasp")?;
                let h = be32(child, 0).unwrap_or(0);
                let v = be32(child, 4).unwrap_or(0);
                if h > 0 && v > 0 && h != v {
                    video.pixel_aspect = Some((h, v));
                }
            }
            b"colr" => {
                if child.len() >= 11 && &child[0..4] == b"nclx" {
                    video.color = Some((
                        be16(child, 4).unwrap_or(0),
                        be16(child, 6).unwrap_or(0),
                        be16(child, 8).unwrap_or(0),
                        child[10] & 0x80 != 0,
                    ));
                }
            }
            b"btrt" => parse_btrt(child, track)?,
            _ => {}
        }
        Ok(())
    })?;
    track.video = Some(video);
    Ok(())
}

fn parse_btrt(body: &[u8], track: &mut Mp4Track) -> Result<()> {
    need(body, 12, "btrt")?;
    let max = be32(body, 4).unwrap_or(0);
    let avg = be32(body, 8).unwrap_or(0);
    if max > 0 {
        track.max_bitrate = Some(max);
    }
    if avg > 0 {
        track.avg_bitrate = Some(avg);
    }
    Ok(())
}

fn parse_audio_entry(
    typ: &[u8; 4],
    body: &[u8],
    track: &mut Mp4Track,
    warnings: &mut Vec<String>,
) -> Result<()> {
    need(body, 28, "audio sample entry")?;
    let version = be16(body, 8).unwrap_or(0);
    let mut audio = AudioTrackInfo {
        channels: be16(body, 16).unwrap_or(0),
        sample_rate: be32(body, 24).unwrap_or(0) >> 16,
        sample_size_bits: be16(body, 18).unwrap_or(0),
        entry_channels: be16(body, 16).unwrap_or(0),
        entry_sample_rate: be32(body, 24).unwrap_or(0) >> 16,
        entry_version: version,
    };
    let children_at = match version {
        0 => 28,
        1 => {
            // QuickTime v1 adds samples/bytes-per-packet fields.
            need(body, 44, "audio sample entry v1")?;
            44
        }
        2 => {
            // QuickTime v2: f64 sample rate + channel count in
            // the extended struct; sizeOfStructOnly at 28.
            need(body, 64, "audio sample entry v2")?;
            let rate = f64::from_be_bytes([
                body[32], body[33], body[34], body[35], body[36], body[37], body[38], body[39],
            ]);
            if rate.is_finite() && rate > 0.0 && rate <= u32::MAX as f64 {
                audio.sample_rate = rate.round() as u32;
                audio.entry_sample_rate = audio.sample_rate;
            }
            let channels = be32(body, 40).unwrap_or(0);
            if channels > 0 && channels <= u16::MAX as u32 {
                audio.channels = channels as u16;
                audio.entry_channels = audio.channels;
            }
            audio.sample_size_bits = be32(body, 48).unwrap_or(0).min(u16::MAX as u32) as u16;
            let struct_only = be32(body, 28).unwrap_or(0) as usize;
            if struct_only >= 56 && 8 + struct_only <= body.len() {
                8 + struct_only
            } else {
                64
            }
        }
        other => {
            warnings.push(format!(
                "track {}: unknown audio sample entry version {other}; codec config not parsed",
                track.id
            ));
            track.audio = Some(audio);
            return Ok(());
        }
    };
    // PCM entry types carry their depth in the name.
    match typ {
        b"in24" => audio.sample_size_bits = 24,
        b"in32" | b"fl32" => audio.sample_size_bits = 32,
        b"fl64" => audio.sample_size_bits = 64,
        _ => {}
    }
    let children = &body[children_at.min(body.len())..];
    parse_audio_children(children, track, &mut audio, warnings)?;
    // esds/alac/dOps resolution wins over entry placeholders.
    if let Some(esds) = &track.esds {
        if let Some(rate) = esds.sampling_frequency.filter(|r| *r > 0) {
            audio.sample_rate = rate;
        }
        if let Some(ch) = esds.channels.filter(|c| *c > 0) {
            audio.channels = ch;
        }
        if track.max_bitrate.is_none() {
            track.max_bitrate = esds.max_bitrate.filter(|b| *b > 0);
        }
        if track.avg_bitrate.is_none() {
            track.avg_bitrate = esds.avg_bitrate.filter(|b| *b > 0);
        }
    }
    track.audio = Some(audio);
    Ok(())
}

fn parse_audio_children(
    children: &[u8],
    track: &mut Mp4Track,
    audio: &mut AudioTrackInfo,
    warnings: &mut Vec<String>,
) -> Result<()> {
    for_each_child(children, "audio sample entry", &mut |typ, child| {
        match typ {
            b"esds" => {
                track.esds = Some(parse_esds(child)?);
            }
            b"alac" => {
                // ALACSpecificConfig after the full-box header.
                need(child, 28, "alac")?;
                audio.sample_size_bits = child[9] as u16;
                if child[13] > 0 {
                    audio.channels = child[13] as u16;
                }
                let rate = be32(child, 24).unwrap_or(0);
                if rate > 0 {
                    audio.sample_rate = rate;
                }
                let avg = be32(child, 20).unwrap_or(0);
                if avg > 0 {
                    track.avg_bitrate = Some(avg);
                }
            }
            b"dOps" => {
                need(child, 11, "dOps")?;
                if child[1] > 0 {
                    audio.channels = child[1] as u16;
                }
                let rate = be32(child, 4).unwrap_or(0);
                if rate > 0 {
                    audio.sample_rate = rate;
                }
            }
            b"fLaC" | b"dfLa" => {
                // Full-box header, then FLAC metadata blocks;
                // STREAMINFO (first) carries rate/channels/bps.
                if child.len() >= 4 + 4 + 18 && child[4] & 0x7F == 0 {
                    let si = &child[8..];
                    let rate =
                        ((si[10] as u32) << 12) | ((si[11] as u32) << 4) | ((si[12] as u32) >> 4);
                    if rate > 0 {
                        audio.sample_rate = rate;
                    }
                    audio.channels = ((si[12] >> 1) & 0x7) as u16 + 1;
                    audio.sample_size_bits =
                        ((((si[12] & 0x1) as u16) << 4) | ((si[13] >> 4) as u16)) + 1;
                }
            }
            b"btrt" => parse_btrt(child, track)?,
            b"wave" => {
                // QuickTime wrapper around the real config boxes.
                parse_audio_children(child, track, audio, warnings)?;
            }
            _ => {}
        }
        Ok(())
    })
}

// ------------------------------------------------------------------
// esds descriptors
// ------------------------------------------------------------------

/// Read one descriptor header at `pos`: tag + variable-length
/// size (7 bits per byte, up to 4 bytes). Returns
/// (tag, payload_start, payload_end, next_pos).
fn read_descriptor(
    data: &[u8],
    pos: usize,
    end: usize,
    ctx: &str,
) -> Result<Option<(u8, usize, usize, usize)>> {
    if pos >= end {
        return Ok(None);
    }
    let tag = data[pos];
    let mut at = pos + 1;
    let mut len: u64 = 0;
    let mut bytes = 0;
    loop {
        if at >= end {
            return invalid(format!("{ctx}: truncated descriptor length"));
        }
        let b = data[at];
        at += 1;
        bytes += 1;
        len = (len << 7) | (b & 0x7F) as u64;
        if b & 0x80 == 0 {
            break;
        }
        if bytes >= 4 {
            return invalid(format!("{ctx}: descriptor length over 4 bytes"));
        }
    }
    let payload_end = at as u64 + len;
    if payload_end > end as u64 {
        return invalid(format!(
            "{ctx}: descriptor 0x{tag:02X} claims {len} bytes, {} available",
            end - at
        ));
    }
    Ok(Some((tag, at, payload_end as usize, payload_end as usize)))
}

fn parse_esds(body: &[u8]) -> Result<EsdsInfo> {
    full_box_version(body, "esds")?;
    let mut info = EsdsInfo {
        object_type: None,
        stream_type: None,
        max_bitrate: None,
        avg_bitrate: None,
        audio_object_type: None,
        core_audio_object_type: None,
        sampling_frequency: None,
        channels: None,
    };
    let mut pos = 4usize;
    while let Some((tag, start, end, next)) = read_descriptor(body, pos, body.len(), "esds")? {
        match tag {
            0x03 => parse_es_descriptor(body, start, end, &mut info)?,
            0x04 => parse_decoder_config(body, start, end, &mut info)?,
            _ => {}
        }
        pos = next;
    }
    Ok(info)
}

fn parse_es_descriptor(data: &[u8], start: usize, end: usize, info: &mut EsdsInfo) -> Result<()> {
    // ES_ID(2) flags(1), then flag-dependent fields.
    if end - start < 3 {
        return invalid("esds: ES_Descriptor too short");
    }
    let flags = data[start + 2];
    let mut pos = start + 3;
    if flags & 0x80 != 0 {
        pos += 2; // dependsOn_ES_ID
    }
    if flags & 0x40 != 0 {
        if pos >= end {
            return invalid("esds: truncated URL length");
        }
        pos += 1 + data[pos] as usize;
    }
    if flags & 0x20 != 0 {
        pos += 2; // OCR_ES_ID
    }
    if pos > end {
        return invalid("esds: ES_Descriptor header overruns descriptor");
    }
    while let Some((tag, dstart, dend, next)) = read_descriptor(data, pos, end, "esds")? {
        if tag == 0x04 {
            parse_decoder_config(data, dstart, dend, info)?;
        }
        pos = next;
    }
    Ok(())
}

fn parse_decoder_config(data: &[u8], start: usize, end: usize, info: &mut EsdsInfo) -> Result<()> {
    // objectType(1) streamType(1) bufferSizeDB(3)
    // maxBitrate(4) avgBitrate(4), then sub-descriptors.
    if end - start < 13 {
        return invalid("esds: DecoderConfigDescriptor too short");
    }
    info.object_type = Some(data[start]);
    info.stream_type = Some(data[start + 1] >> 2);
    info.max_bitrate = be32(data, start + 5);
    info.avg_bitrate = be32(data, start + 9);
    let mut pos = start + 13;
    while let Some((tag, dstart, dend, next)) = read_descriptor(data, pos, end, "esds")? {
        if tag == 0x05 {
            parse_audio_specific_config(&data[dstart..dend], info);
        }
        pos = next;
    }
    Ok(())
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl BitReader<'_> {
    fn get(&mut self, bits: usize) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..bits {
            let byte = *self.data.get(self.pos / 8)?;
            let bit = (byte >> (7 - (self.pos % 8))) & 1;
            value = (value << 1) | bit as u32;
            self.pos += 1;
        }
        Some(value)
    }
}

const AAC_SAMPLE_RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

fn read_aac_frequency(reader: &mut BitReader) -> Option<u32> {
    let index = reader.get(4)? as usize;
    if index == 0xF {
        reader.get(24)
    } else {
        AAC_SAMPLE_RATES.get(index).copied()
    }
}

fn parse_audio_specific_config(data: &[u8], info: &mut EsdsInfo) {
    // Semantic oddities (short DSI, reserved indices) leave
    // fields unset rather than refusing the whole probe;
    // structural overruns were already refused above.
    let mut reader = BitReader { data, pos: 0 };
    let Some(mut aot) = reader.get(5) else { return };
    if aot == 31 {
        let Some(ext) = reader.get(6) else { return };
        aot = 32 + ext;
    }
    info.audio_object_type = Some(aot as u16);
    let Some(freq) = read_aac_frequency(&mut reader) else {
        return;
    };
    info.sampling_frequency = Some(freq);
    let Some(channel_config) = reader.get(4) else {
        return;
    };
    info.channels = match channel_config {
        0 => None,
        7 => Some(8),
        n => Some(n as u16),
    };
    if aot == 5 || aot == 29 {
        // SBR/PS wrapper: extension frequency is the output
        // rate, followed by the core object type.
        if let Some(ext_freq) = read_aac_frequency(&mut reader) {
            info.sampling_frequency = Some(ext_freq);
        }
        if let Some(core) = reader.get(5) {
            info.core_audio_object_type = Some(core as u16);
        }
    }
}

// ------------------------------------------------------------------
// Metadata: udta / meta / ilst / chpl
// ------------------------------------------------------------------

fn parse_udta(body: &[u8], info: &mut Mp4Info) -> Result<()> {
    for_each_child(body, "udta", &mut |typ, child| {
        match typ {
            b"meta" => parse_meta(child, info)?,
            b"chpl" => parse_chpl(child, info)?,
            // QuickTime-style direct text atoms.
            b"\xA9nam" | b"\xA9ART" | b"\xA9alb" | b"\xA9day" | b"\xA9gen" | b"\xA9cmt"
            | b"\xA9too" | b"\xA9wrt" | b"\xA9cpy" => {
                if let Some(text) = qt_text(child).filter(|s| !s.is_empty()) {
                    apply_text_atom(typ, text, &mut info.metadata);
                }
            }
            _ => {}
        }
        Ok(())
    })
}

/// QuickTime text payload: either raw text, or
/// length(u16) + language(u16) + text.
fn qt_text(body: &[u8]) -> Option<String> {
    if body.len() >= 4 {
        let len = be16(body, 0)? as usize;
        if len > 0 && 4 + len <= body.len() {
            let text = String::from_utf8_lossy(&body[4..4 + len])
                .trim_end_matches('\0')
                .trim()
                .to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    let text = String::from_utf8_lossy(body)
        .trim_end_matches('\0')
        .trim()
        .to_string();
    (!text.is_empty()).then_some(text)
}

fn parse_meta(body: &[u8], info: &mut Mp4Info) -> Result<()> {
    // meta is a full box: version/flags precede children.
    full_box_version(body, "meta")?;
    for_each_child(&body[4..], "meta", &mut |typ, child| {
        if typ == b"ilst" {
            parse_ilst(child, info)?;
        }
        Ok(())
    })
}

fn parse_ilst(body: &[u8], info: &mut Mp4Info) -> Result<()> {
    let mut items = 0usize;
    for_each_child(body, "ilst", &mut |typ, child| {
        items += 1;
        if items > MAX_METADATA_ITEMS {
            return invalid(format!("ilst: more than {MAX_METADATA_ITEMS} items"));
        }
        parse_ilst_item(typ, child, info)
    })
}

fn parse_ilst_item(typ: &[u8; 4], body: &[u8], info: &mut Mp4Info) -> Result<()> {
    let mut data: Option<(u32, &[u8])> = None;
    let mut mean: Option<String> = None;
    let mut name: Option<String> = None;
    for_each_child(body, "ilst item", &mut |child_typ, child| {
        match child_typ {
            b"data" => {
                need(child, 8, "ilst data")?;
                let type_indicator = be32(child, 0).unwrap_or(0);
                data = Some((type_indicator, &child[8..]));
            }
            b"mean" | b"name" => {
                full_box_version(child, "ilst mean/name")?;
                let text = String::from_utf8_lossy(&child[4..])
                    .trim_end_matches('\0')
                    .trim()
                    .to_string();
                if child_typ == b"mean" {
                    mean = Some(text);
                } else {
                    name = Some(text);
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    let Some((type_indicator, value)) = data else {
        info.warnings.push(format!(
            "ilst item '{}' has no data box; skipped",
            fourcc_text(typ)
        ));
        return Ok(());
    };
    let meta = &mut info.metadata;
    match typ {
        b"covr" => {
            let mime = match type_indicator {
                13 => Some("image/jpeg"),
                14 => Some("image/png"),
                _ => None,
            };
            match mime {
                Some(mime) if !value.is_empty() && value.len() <= MAX_COVER_BYTES => {
                    if meta.cover.is_none() {
                        meta.cover = Some(Mp4Cover {
                            mime: mime.to_string(),
                            bytes: value.to_vec(),
                        });
                    }
                }
                Some(_) => info
                    .warnings
                    .push("covr cover art empty or oversized; skipped".to_string()),
                None => info.warnings.push(format!(
                    "covr cover art type {type_indicator} not JPEG/PNG; skipped"
                )),
            }
        }
        b"trkn" | b"disk" => {
            // Reserved(2) number(2) total(2) ...
            if value.len() >= 6 {
                let number = be16(value, 2).unwrap_or(0) as u32;
                let total = be16(value, 4).unwrap_or(0) as u32;
                if typ == b"trkn" {
                    meta.track_number = (number > 0).then_some(number);
                    meta.track_total = (total > 0).then_some(total);
                } else {
                    meta.disc_number = (number > 0).then_some(number);
                    meta.disc_total = (total > 0).then_some(total);
                }
            }
        }
        b"gnre" => {
            if value.len() >= 2 {
                let id = be16(value, 0).unwrap_or(0);
                meta.genre_id = Some(id);
                if meta.genre.is_none() {
                    meta.genre = id3v1_genre(id).map(|s| s.to_string());
                }
            }
        }
        b"tmpo" => {
            if value.len() >= 2 {
                meta.bpm = Some(be16(value, 0).unwrap_or(0) as u32).filter(|b| *b > 0);
            }
        }
        b"cpil" | b"pgap" => {
            if typ == b"cpil" && !value.is_empty() {
                meta.compilation = Some(value[0] != 0);
            }
        }
        b"----" => {
            if let Some(text) = decode_data_text(type_indicator, value) {
                let key = match (mean, name) {
                    (Some(mean), Some(name)) => format!("{mean}/{name}"),
                    (_, Some(name)) => name,
                    _ => "----".to_string(),
                };
                push_custom(meta, key, text);
            }
        }
        _ => {
            if let Some(text) = decode_data_text(type_indicator, value) {
                if !apply_text_atom(typ, text.clone(), meta) {
                    push_custom(meta, fourcc_text(typ), text);
                }
            }
        }
    }
    Ok(())
}

fn push_custom(meta: &mut Mp4Metadata, key: String, value: String) {
    if meta.custom.len() < MAX_CUSTOM_ITEMS {
        meta.custom.push((key, value));
    }
}

/// Apply a known text atom; false when the atom is unknown
/// (caller files it under custom).
fn apply_text_atom(typ: &[u8; 4], text: String, meta: &mut Mp4Metadata) -> bool {
    let slot = match typ {
        b"\xA9nam" => &mut meta.title,
        b"\xA9ART" => &mut meta.artist,
        b"aART" => &mut meta.album_artist,
        b"\xA9alb" => &mut meta.album,
        b"\xA9gen" => &mut meta.genre,
        b"\xA9day" => &mut meta.date,
        b"\xA9wrt" => &mut meta.composer,
        b"\xA9too" => &mut meta.encoder,
        b"\xA9cmt" => &mut meta.comment,
        b"desc" | b"ldes" => &mut meta.description,
        b"\xA9lyr" => &mut meta.lyrics,
        b"\xA9cpy" => &mut meta.copyright,
        b"\xA9grp" => &mut meta.grouping,
        _ => return false,
    };
    if slot.is_none() && !text.is_empty() {
        *slot = Some(text);
    }
    true
}

/// Decode an ilst `data` payload by its type indicator:
/// 1 = UTF-8, 2 = UTF-16BE, 0 = reserved (treated as
/// UTF-8/latin-1 text, common in the wild). Other types
/// (integers, images) are handled by the caller.
fn decode_data_text(type_indicator: u32, value: &[u8]) -> Option<String> {
    if value.len() > MAX_TEXT_BYTES {
        return None;
    }
    let text = match type_indicator {
        1 | 0 => String::from_utf8_lossy(value).into_owned(),
        2 => decode_utf16be(value),
        _ => return None,
    };
    let text = text.trim_end_matches('\0').trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn decode_utf16be(value: &[u8]) -> String {
    let units: Vec<u16> = value
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    // Strip a BOM when present.
    let units = match units.first() {
        Some(0xFEFF) => &units[1..],
        _ => &units[..],
    };
    String::from_utf16_lossy(units)
}

/// ID3v1 genre by `gnre` id (stored value = index + 1).
fn id3v1_genre(id: u16) -> Option<&'static str> {
    const GENRES: [&str; 80] = [
        "Blues",
        "Classic Rock",
        "Country",
        "Dance",
        "Disco",
        "Funk",
        "Grunge",
        "Hip-Hop",
        "Jazz",
        "Metal",
        "New Age",
        "Oldies",
        "Other",
        "Pop",
        "R&B",
        "Rap",
        "Reggae",
        "Rock",
        "Techno",
        "Industrial",
        "Alternative",
        "Ska",
        "Death Metal",
        "Pranks",
        "Soundtrack",
        "Euro-Techno",
        "Ambient",
        "Trip-Hop",
        "Vocal",
        "Jazz+Funk",
        "Fusion",
        "Trance",
        "Classical",
        "Instrumental",
        "Acid",
        "House",
        "Game",
        "Sound Clip",
        "Gospel",
        "Noise",
        "AlternRock",
        "Bass",
        "Soul",
        "Punk",
        "Space",
        "Meditative",
        "Instrumental Pop",
        "Instrumental Rock",
        "Ethnic",
        "Gothic",
        "Darkwave",
        "Techno-Industrial",
        "Electronic",
        "Pop-Folk",
        "Eurodance",
        "Dream",
        "Southern Rock",
        "Comedy",
        "Cult",
        "Gangsta",
        "Top 40",
        "Christian Rap",
        "Pop/Funk",
        "Jungle",
        "Native American",
        "Cabaret",
        "New Wave",
        "Psychadelic",
        "Rave",
        "Showtunes",
        "Trailer",
        "Lo-Fi",
        "Tribal",
        "Acid Punk",
        "Acid Jazz",
        "Polka",
        "Retro",
        "Musical",
        "Rock & Roll",
        "Hard Rock",
    ];
    GENRES.get(id.checked_sub(1)? as usize).copied()
}

/// Nero `chpl` chapters: full box (version 1), reserved
/// byte, chapter count, then per chapter a 100 ns start
/// time and a length-prefixed UTF-8 title.
fn parse_chpl(body: &[u8], info: &mut Mp4Info) -> Result<()> {
    let version = full_box_version(body, "chpl")?;
    if version != 1 {
        info.warnings
            .push(format!("chpl version {version} not parsed"));
        return Ok(());
    }
    need(body, 9, "chpl")?;
    let count = be32(body, 5).unwrap_or(0) as usize;
    if count > MAX_CHAPTERS {
        return invalid(format!("chpl: {count} chapters"));
    }
    let mut pos = 9usize;
    for _ in 0..count {
        if pos + 9 > body.len() {
            return invalid("chpl: truncated chapter entry");
        }
        let start_100ns = be64(body, pos).unwrap_or(0);
        let title_len = body[pos + 8] as usize;
        pos += 9;
        if pos + title_len > body.len() {
            return invalid(format!(
                "chpl: chapter title claims {title_len} bytes, {} available",
                body.len() - pos
            ));
        }
        let title = String::from_utf8_lossy(&body[pos..pos + title_len])
            .trim()
            .to_string();
        pos += title_len;
        info.chapters.push(Mp4Chapter {
            title: (!title.is_empty()).then_some(title),
            start_secs: start_100ns as f64 / 10_000_000.0,
        });
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_fixtures {
    //! Spec-built synthetic MP4/M4A files (no encoder
    //! involved), shared by the track/library/video/
    //! subtitle tests.

    pub fn bx(typ: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(typ);
        out.extend_from_slice(body);
        out
    }

    pub fn full_bx(typ: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
        let mut inner = vec![version];
        inner.extend_from_slice(&flags.to_be_bytes()[1..]);
        inner.extend_from_slice(body);
        bx(typ, &inner)
    }

    pub(crate) fn mvhd(timescale: u32, duration: u32) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&0u32.to_be_bytes()); // created
        body.extend_from_slice(&0u32.to_be_bytes()); // modified
        body.extend_from_slice(&timescale.to_be_bytes());
        body.extend_from_slice(&duration.to_be_bytes());
        body.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
        body.extend_from_slice(&0x0100u16.to_be_bytes()); // volume
        body.extend_from_slice(&[0; 10]);
        body.extend_from_slice(&[0; 36]); // matrix
        body.extend_from_slice(&[0; 24]); // predefined
        body.extend_from_slice(&3u32.to_be_bytes()); // next track id
        full_bx(b"mvhd", 0, 0, &body)
    }

    pub(crate) fn tkhd(id: u32, duration: u32, width: u32, height: u32) -> Vec<u8> {
        tkhd_flags(id, duration, width, height, 0x3)
    }

    pub(crate) fn tkhd_flags(
        id: u32,
        duration: u32,
        width: u32,
        height: u32,
        flags: u32,
    ) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&id.to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes()); // reserved
        body.extend_from_slice(&duration.to_be_bytes());
        body.extend_from_slice(&[0; 8]); // reserved
        body.extend_from_slice(&0i16.to_be_bytes()); // layer
        body.extend_from_slice(&0i16.to_be_bytes()); // alternate group
        body.extend_from_slice(&0x0100u16.to_be_bytes()); // volume
        body.extend_from_slice(&0u16.to_be_bytes());
        body.extend_from_slice(&[0; 36]); // matrix
        body.extend_from_slice(&(width << 16).to_be_bytes());
        body.extend_from_slice(&(height << 16).to_be_bytes());
        full_bx(b"tkhd", 0, flags, &body)
    }

    pub(crate) fn mdhd(timescale: u32, duration: u32, lang: &str) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&timescale.to_be_bytes());
        body.extend_from_slice(&duration.to_be_bytes());
        let packed = lang
            .bytes()
            .fold(0u16, |acc, c| (acc << 5) | (c - 0x60) as u16);
        body.extend_from_slice(&packed.to_be_bytes());
        body.extend_from_slice(&0u16.to_be_bytes());
        full_bx(b"mdhd", 0, 0, &body)
    }

    pub(crate) fn hdlr(handler: &[u8; 4], name: &str) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&0u32.to_be_bytes()); // pre_defined
        body.extend_from_slice(handler);
        body.extend_from_slice(&[0; 12]); // reserved
        body.extend_from_slice(name.as_bytes());
        body.push(0);
        full_bx(b"hdlr", 0, 0, &body)
    }

    pub(crate) fn stts(entries: &[(u32, u32)]) -> Vec<u8> {
        let mut body = (entries.len() as u32).to_be_bytes().to_vec();
        for (count, delta) in entries {
            body.extend_from_slice(&count.to_be_bytes());
            body.extend_from_slice(&delta.to_be_bytes());
        }
        full_bx(b"stts", 0, 0, &body)
    }

    pub(crate) fn stsz_const(size: u32, count: u32) -> Vec<u8> {
        let mut body = size.to_be_bytes().to_vec();
        body.extend_from_slice(&count.to_be_bytes());
        full_bx(b"stsz", 0, 0, &body)
    }

    pub(crate) fn stco(offset: u32) -> Vec<u8> {
        let mut body = 1u32.to_be_bytes().to_vec();
        body.extend_from_slice(&offset.to_be_bytes());
        full_bx(b"stco", 0, 0, &body)
    }

    pub(crate) fn stsc() -> Vec<u8> {
        let mut body = 1u32.to_be_bytes().to_vec();
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&100_000u32.to_be_bytes()); // samples per chunk
        body.extend_from_slice(&1u32.to_be_bytes());
        full_bx(b"stsc", 0, 0, &body)
    }

    pub(crate) fn stsd(entry: Vec<u8>) -> Vec<u8> {
        let mut body = 1u32.to_be_bytes().to_vec();
        body.extend_from_slice(&entry);
        full_bx(b"stsd", 0, 0, &body)
    }

    pub(crate) fn descriptor(tag: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        // Single-byte length when it fits (fixtures stay small).
        assert!(payload.len() < 128);
        out.push(payload.len() as u8);
        out.extend_from_slice(payload);
        out
    }

    /// esds for AAC LC, 44.1 kHz, stereo.
    pub fn esds_aac_lc() -> Vec<u8> {
        // AudioSpecificConfig: AOT 2 (00010), freq index 4
        // (0100 = 44100), channels 2 (0010) -> 0x12 0x10.
        let dsi = descriptor(0x05, &[0x12, 0x10]);
        let mut decoder_config = vec![0x40, 0x15]; // MPEG-4 Audio, audio stream
        decoder_config.extend_from_slice(&[0, 0x10, 0]); // bufferSizeDB
        decoder_config.extend_from_slice(&256_000u32.to_be_bytes()); // max
        decoder_config.extend_from_slice(&192_000u32.to_be_bytes()); // avg
        decoder_config.extend_from_slice(&dsi);
        let mut es = vec![0, 1, 0]; // ES_ID 1, flags 0
        es.extend_from_slice(&descriptor(0x04, &decoder_config));
        es.extend_from_slice(&descriptor(0x06, &[0x02])); // SLConfig
        full_bx(b"esds", 0, 0, &descriptor(0x03, &es))
    }

    pub(crate) fn mp4a_entry() -> Vec<u8> {
        let mut body = vec![0u8; 28];
        body[16..18].copy_from_slice(&2u16.to_be_bytes()); // channels
        body[18..20].copy_from_slice(&16u16.to_be_bytes()); // sample size
        body[24..28].copy_from_slice(&(44100u32 << 16).to_be_bytes());
        body.extend_from_slice(&esds_aac_lc());
        bx(b"mp4a", &body)
    }

    pub(crate) fn avc1_entry(width: u16, height: u16) -> Vec<u8> {
        let mut body = vec![0u8; 78];
        body[24..26].copy_from_slice(&width.to_be_bytes());
        body[26..28].copy_from_slice(&height.to_be_bytes());
        body[28..32].copy_from_slice(&0x0048_0000u32.to_be_bytes()); // 72 dpi
        body[32..36].copy_from_slice(&0x0048_0000u32.to_be_bytes());
        body[40..42].copy_from_slice(&1u16.to_be_bytes()); // frame count
        let name = b"Harbor encoder";
        body[42] = name.len() as u8;
        body[43..43 + name.len()].copy_from_slice(name);
        body[74..76].copy_from_slice(&0x18u16.to_be_bytes()); // depth 24
        body[76..78].copy_from_slice(&(-1i16).to_be_bytes());
        // avcC: version, High profile (100), compat, level 4.0.
        body.extend_from_slice(&bx(b"avcC", &[1, 100, 0x00, 40, 0xFF, 0xE1, 0, 0, 1, 0, 0]));
        // colr nclx BT.709 limited range.
        let mut colr = b"nclx".to_vec();
        colr.extend_from_slice(&1u16.to_be_bytes());
        colr.extend_from_slice(&1u16.to_be_bytes());
        colr.extend_from_slice(&1u16.to_be_bytes());
        colr.push(0);
        body.extend_from_slice(&bx(b"colr", &colr));
        bx(b"avc1", &body)
    }

    pub(crate) fn tx3g_entry() -> Vec<u8> {
        let mut body = vec![0u8; 8];
        body.extend_from_slice(&[0; 32]); // display flags, justification, colors, textbox
        bx(b"tx3g", &body)
    }

    pub(crate) fn trak(
        tkhd: Vec<u8>,
        mdhd: Vec<u8>,
        hdlr: Vec<u8>,
        stbl_children: Vec<Vec<u8>>,
    ) -> Vec<u8> {
        trak_extra(tkhd, mdhd, hdlr, stbl_children, Vec::new())
    }

    pub(crate) fn trak_extra(
        tkhd: Vec<u8>,
        mdhd: Vec<u8>,
        hdlr: Vec<u8>,
        stbl_children: Vec<Vec<u8>>,
        extra: Vec<Vec<u8>>,
    ) -> Vec<u8> {
        let stbl = bx(b"stbl", &stbl_children.concat());
        let minf = bx(b"minf", &stbl);
        let mdia = bx(b"mdia", &[mdhd, hdlr, minf].concat());
        let mut children = vec![tkhd, mdia];
        children.extend(extra);
        bx(b"trak", &children.concat())
    }

    pub(crate) fn data_atom(type_indicator: u32, value: &[u8]) -> Vec<u8> {
        let mut body = type_indicator.to_be_bytes().to_vec();
        body.extend_from_slice(&0u32.to_be_bytes()); // locale
        body.extend_from_slice(value);
        bx(b"data", &body)
    }

    pub(crate) fn text_item(typ: &[u8; 4], text: &str) -> Vec<u8> {
        bx(typ, &data_atom(1, text.as_bytes()))
    }

    pub(crate) fn ilst() -> Vec<u8> {
        let mut items = Vec::new();
        items.extend(text_item(b"\xA9nam", "Blue in Green"));
        items.extend(text_item(b"\xA9ART", "Miles Davis"));
        items.extend(text_item(b"aART", "Miles Davis Quintet"));
        items.extend(text_item(b"\xA9alb", "Kind of Blue"));
        // gnre: Jazz is ID3v1 index 8, stored as 9.
        items.extend(bx(b"gnre", &data_atom(0, &9u16.to_be_bytes())));
        items.extend(text_item(b"\xA9day", "1959-08-17"));
        let mut trkn = vec![0u8; 8];
        trkn[2..4].copy_from_slice(&3u16.to_be_bytes());
        trkn[4..6].copy_from_slice(&5u16.to_be_bytes());
        items.extend(bx(b"trkn", &data_atom(0, &trkn)));
        let mut disk = vec![0u8; 6];
        disk[2..4].copy_from_slice(&1u16.to_be_bytes());
        disk[4..6].copy_from_slice(&1u16.to_be_bytes());
        items.extend(bx(b"disk", &data_atom(0, &disk)));
        items.extend(text_item(b"\xA9wrt", "Bill Evans"));
        items.extend(text_item(b"\xA9too", "Crabby test muxer"));
        items.extend(bx(
            b"covr",
            &data_atom(13, b"\xFF\xD8\xFF\xE0fake-jpeg-cover"),
        ));
        // ---- freeform atom.
        let mean = full_bx(b"mean", 0, 0, b"com.apple.iTunes");
        let name = full_bx(b"name", 0, 0, b"iTunSMPB");
        let freeform = [mean, name, data_atom(1, b" 00000000 00000840")].concat();
        items.extend(bx(b"----", &freeform));
        bx(b"ilst", &items)
    }

    pub(crate) fn chpl() -> Vec<u8> {
        let mut body = vec![0u8]; // reserved
        body.extend_from_slice(&2u32.to_be_bytes());
        for (secs, title) in [(0u64, "Intro"), (60, "Piano solo")] {
            body.extend_from_slice(&(secs * 10_000_000).to_be_bytes());
            body.push(title.len() as u8);
            body.extend_from_slice(title.as_bytes());
        }
        full_bx(b"chpl", 1, 0, &body)
    }

    pub(crate) fn udta_with_metadata() -> Vec<u8> {
        let meta = full_bx(b"meta", 0, 0, &ilst());
        bx(b"udta", &[meta, chpl()].concat())
    }

    /// M4A: AAC LC stereo 44.1 kHz, 187 s, full ilst
    /// metadata + chapters, faststart (moov before mdat).
    pub fn sample_m4a() -> Vec<u8> {
        let mut ftyp_body = b"M4A ".to_vec();
        ftyp_body.extend_from_slice(&0u32.to_be_bytes());
        ftyp_body.extend_from_slice(b"M4A mp42isom");
        let ftyp = bx(b"ftyp", &ftyp_body);
        let audio_trak = trak(
            tkhd(1, 187_000, 0, 0),
            mdhd(44_100, 44_100 * 187, "eng"),
            hdlr(b"soun", "SoundHandler"),
            vec![
                stsd(mp4a_entry()),
                stts(&[(8065, 1024)]),
                stsc(),
                stsz_const(128, 8065),
                stco(0),
            ],
        );
        let moov = bx(
            b"moov",
            &[mvhd(1000, 187_000), audio_trak, udta_with_metadata()].concat(),
        );
        let mdat = bx(b"mdat", &[0u8; 64]);
        [ftyp, moov, mdat].concat()
    }

    /// Same M4A with moov at the end (mdat first, optionally
    /// padded past a head window).
    pub fn sample_m4a_moov_at_end(mdat_payload: usize) -> Vec<u8> {
        let faststart = sample_m4a();
        // Rebuild by moving the moov box after a fresh mdat.
        let ftyp_len = 8 + 20;
        let moov_len = {
            let size = u32::from_be_bytes([
                faststart[ftyp_len],
                faststart[ftyp_len + 1],
                faststart[ftyp_len + 2],
                faststart[ftyp_len + 3],
            ]) as usize;
            size
        };
        let moov = &faststart[ftyp_len..ftyp_len + moov_len];
        let mut out = faststart[..ftyp_len].to_vec();
        out.extend(bx(b"mdat", &vec![0u8; mdat_payload]));
        out.extend_from_slice(moov);
        out
    }

    /// MP4: H.264 1920x1080 @24fps 10 s + AAC LC + Spanish
    /// tx3g subtitles + QuickTime chapter track, metadata +
    /// chpl chapters, faststart.
    /// Sample offsets point into the mdat payload so the
    /// video sample index expands too.
    pub fn sample_mp4() -> Vec<u8> {
        build_sample_mp4(0)
    }

    fn build_sample_mp4(mdat_payload_offset: u32) -> Vec<u8> {
        let mut ftyp_body = b"isom".to_vec();
        ftyp_body.extend_from_slice(&512u32.to_be_bytes());
        ftyp_body.extend_from_slice(b"isomiso2avc1mp41");
        let ftyp = bx(b"ftyp", &ftyp_body);
        let chapter_ref = bx(b"tref", &bx(b"chap", &4u32.to_be_bytes()));
        let video_trak = trak_extra(
            tkhd(1, 10_000, 1920, 1080),
            mdhd(24_000, 240_000, "und"),
            hdlr(b"vide", "VideoHandler"),
            vec![
                stsd(avc1_entry(1920, 1080)),
                stts(&[(240, 1000)]),
                stsc(),
                stsz_const(16, 240),
                stco(mdat_payload_offset),
            ],
            vec![chapter_ref],
        );
        let audio_trak = trak(
            tkhd(2, 10_000, 0, 0),
            mdhd(44_100, 441_000, "eng"),
            hdlr(b"soun", "SoundHandler"),
            vec![
                stsd(mp4a_entry()),
                stts(&[(431, 1024)]),
                stsc(),
                stsz_const(16, 431),
                stco(mdat_payload_offset),
            ],
        );
        let text_trak = trak(
            tkhd(3, 10_000, 0, 0),
            mdhd(1000, 10_000, "spa"),
            hdlr(b"text", "Spanish subtitles"),
            vec![stsd(tx3g_entry()), stts(&[(4, 2500)]), stsz_const(8, 4)],
        );
        // QuickTime chapter track: disabled text track the
        // video track references via tref/chap.
        let mut text_entry_body = vec![0u8; 8];
        text_entry_body.extend_from_slice(&[0; 32]);
        let chapter_trak = trak(
            tkhd_flags(4, 10_000, 0, 0, 0),
            mdhd(1000, 10_000, "eng"),
            hdlr(b"text", "Chapter names"),
            vec![
                stsd(bx(b"text", &text_entry_body)),
                stts(&[(2, 5000)]),
                stsz_const(8, 2),
            ],
        );
        let moov = bx(
            b"moov",
            &[
                mvhd(1000, 10_000),
                video_trak,
                audio_trak,
                text_trak,
                chapter_trak,
                udta_with_metadata(),
            ]
            .concat(),
        );
        // Payload large enough for the indexed samples.
        let mdat = bx(b"mdat", &vec![0u8; 240 * 16 + 431 * 16]);
        let file = [ftyp.clone(), moov, mdat].concat();
        if mdat_payload_offset == 0 {
            // Second pass with the real mdat payload offset
            // (box lengths are unchanged by the stco values).
            let offset = (file.len() - (240 * 16 + 431 * 16)) as u32;
            return build_sample_mp4(offset);
        }
        file
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::*;
    use super::*;

    #[test]
    fn m4a_probe_reads_brands_tracks_metadata_chapters() {
        let info = parse_mp4(&sample_m4a()).unwrap();
        assert_eq!(info.major_brand.as_deref(), Some("M4A "));
        assert_eq!(info.minor_version, Some(0));
        assert_eq!(info.compatible_brands, vec!["M4A ", "mp42", "isom"]);
        assert_eq!(info.container_label(), "M4A");
        assert_eq!(info.faststart, Some(true));
        assert!(!info.fragmented);
        assert!(!info.truncated);
        assert_eq!(info.movie_timescale, 1000);
        assert_eq!(info.duration_secs, Some(187.0));
        assert!(info.is_audio_only());

        assert_eq!(info.tracks.len(), 1);
        let track = &info.tracks[0];
        assert_eq!(track.id, 1);
        assert_eq!(track.kind, TrackKind::Audio);
        assert_eq!(track.handler, "soun");
        assert_eq!(track.language, "eng");
        assert!(track.enabled);
        assert_eq!(track.name, None, "generic handler name suppressed");
        assert_eq!(track.sample_entry, "mp4a");
        assert_eq!(track.codec_label, "AAC LC");
        let audio = track.audio.as_ref().unwrap();
        assert_eq!((audio.channels, audio.sample_rate), (2, 44_100));
        assert_eq!(audio.sample_size_bits, 16);
        let esds = track.esds.as_ref().unwrap();
        assert_eq!(esds.object_type, Some(0x40));
        assert_eq!(esds.audio_object_type, Some(2));
        assert_eq!(esds.sampling_frequency, Some(44_100));
        assert_eq!(esds.channels, Some(2));
        assert_eq!(esds.max_bitrate, Some(256_000));
        assert_eq!(track.sample_count, 8065);
        assert_eq!(track.total_sample_bytes, 8065 * 128);
        assert_eq!(track.duration_secs, Some(187.0));

        let meta = &info.metadata;
        assert_eq!(meta.title.as_deref(), Some("Blue in Green"));
        assert_eq!(meta.artist.as_deref(), Some("Miles Davis"));
        assert_eq!(meta.album_artist.as_deref(), Some("Miles Davis Quintet"));
        assert_eq!(meta.album.as_deref(), Some("Kind of Blue"));
        assert_eq!(meta.genre.as_deref(), Some("Jazz"));
        assert_eq!(meta.genre_id, Some(9));
        assert_eq!(meta.date.as_deref(), Some("1959-08-17"));
        assert_eq!(meta.year(), Some(1959));
        assert_eq!(meta.track_number, Some(3));
        assert_eq!(meta.track_total, Some(5));
        assert_eq!(meta.disc_number, Some(1));
        assert_eq!(meta.composer.as_deref(), Some("Bill Evans"));
        assert_eq!(meta.encoder.as_deref(), Some("Crabby test muxer"));
        let cover = meta.cover.as_ref().unwrap();
        assert_eq!(cover.mime, "image/jpeg");
        assert!(cover.bytes.starts_with(b"\xFF\xD8"));
        assert_eq!(
            meta.custom,
            vec![(
                "com.apple.iTunes/iTunSMPB".to_string(),
                "00000000 00000840".to_string()
            )]
        );

        assert_eq!(info.chapters.len(), 2);
        assert_eq!(info.chapters[0].title.as_deref(), Some("Intro"));
        assert_eq!(info.chapters[0].start_secs, 0.0);
        assert_eq!(info.chapters[1].title.as_deref(), Some("Piano solo"));
        assert_eq!(info.chapters[1].start_secs, 60.0);

        let lines = info.summary_lines();
        assert!(lines[0].contains("M4A"), "{lines:?}");
        assert!(lines[0].contains("faststart"), "{lines:?}");
        assert!(
            lines.iter().any(|l| l.contains("AAC LC (mp4a)")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("2 chapter(s)")),
            "{lines:?}"
        );
    }

    #[test]
    fn mp4_probe_reads_video_audio_subtitle_tracks() {
        let info = parse_mp4(&sample_mp4()).unwrap();
        assert_eq!(info.major_brand.as_deref(), Some("isom"));
        assert_eq!(info.duration_secs, Some(10.0));
        assert_eq!(info.tracks.len(), 4);

        let video = info.first_video_track().unwrap();
        assert_eq!(video.codec_label, "H.264");
        assert_eq!(video.sample_entry, "avc1");
        let dims = video.video.as_ref().unwrap();
        assert_eq!((dims.width, dims.height), (1920, 1080));
        assert_eq!(dims.compressor_name.as_deref(), Some("Harbor encoder"));
        assert_eq!(dims.color, Some((1, 1, 1, false)));
        assert_eq!(
            video.codec_profile.as_deref(),
            Some("High profile, level 4.0")
        );
        assert_eq!(video.fps(), Some(24.0));
        assert_eq!(
            (video.display_width, video.display_height),
            (1920.0, 1080.0)
        );

        let audio = info.first_audio_track().unwrap();
        assert_eq!(audio.codec_label, "AAC LC");

        let subs: Vec<_> = info.subtitle_tracks().collect();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].id, 3);
        assert_eq!(subs[0].kind, TrackKind::Text);
        assert_eq!(subs[0].codec_label, "3GPP timed text");
        assert_eq!(subs[0].language, "spa");
        assert_eq!(subs[0].name.as_deref(), Some("Spanish subtitles"));
        assert!(subs[0].describe().contains("spa"), "{}", subs[0].describe());
        // The tref/chap-referenced text track is a chapter
        // track, not a second subtitle track.
        let chapter = &info.tracks[3];
        assert_eq!(chapter.kind, TrackKind::Chapter);
        assert!(!chapter.enabled);
        assert_eq!(info.tracks[0].chapter_track_ids, vec![4]);
    }

    #[test]
    fn moov_at_end_layout_and_path_probe() {
        let data = sample_m4a_moov_at_end(1024);
        let info = parse_mp4(&data).unwrap();
        assert_eq!(info.faststart, Some(false));
        assert_eq!(info.metadata.title.as_deref(), Some("Blue in Green"));
        assert!(info.moov_offset > info.mdat_offset.unwrap());

        // Head window that ends inside mdat: no moov, honest error.
        let head = &data[..512];
        match parse_mp4(head) {
            Err(Mp4Error::Invalid(m)) => assert!(m.contains("no moov"), "{m}"),
            other => panic!("expected no-moov error, got {other:?}"),
        }

        // Path probe seek-walks past a 5 MiB mdat.
        let dir = std::env::temp_dir().join(format!("crabby-mp4-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("moov-at-end.m4a");
        std::fs::write(&path, sample_m4a_moov_at_end(5 * 1024 * 1024)).unwrap();
        let info = probe_mp4_path(&path).unwrap();
        assert_eq!(info.faststart, Some(false));
        assert_eq!(info.duration_secs, Some(187.0));
        assert_eq!(info.metadata.artist.as_deref(), Some("Miles Davis"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ffmpeg_fixtures_cross_check() {
        // Same fixtures ffprobe reports as isom/avc1 64x48 1s
        // and qt/jpeg 64x48 1s.
        let info = parse_mp4(include_bytes!("../tests/fixtures/tone-h264.mp4")).unwrap();
        assert_eq!(info.major_brand.as_deref(), Some("isom"));
        assert_eq!(info.minor_version, Some(512));
        assert_eq!(info.compatible_brands, vec!["isom", "iso2", "avc1", "mp41"]);
        assert_eq!(info.duration_secs, Some(1.0));
        let video = info.first_video_track().unwrap();
        assert_eq!(video.codec_label, "H.264");
        let dims = video.video.as_ref().unwrap();
        assert_eq!((dims.width, dims.height), (64, 48));
        assert_eq!(video.sample_count, 5);
        assert!(
            info.metadata
                .encoder
                .as_deref()
                .unwrap_or("")
                .starts_with("Lavf"),
            "{:?}",
            info.metadata.encoder
        );

        let info = parse_mp4(include_bytes!("../tests/fixtures/tone-mjpeg.mov")).unwrap();
        assert_eq!(info.major_brand.as_deref(), Some("qt  "));
        assert_eq!(info.container_label(), "QuickTime movie");
        let video = info.first_video_track().unwrap();
        assert_eq!(video.codec_label, "Motion JPEG");
        assert_eq!(info.duration_secs, Some(1.0));
    }

    #[test]
    fn alac_and_he_aac_entries_resolve() {
        // ALAC entry: alac config overrides placeholder rate.
        // Config body after the full-box header: frameLength(4)
        // compat(1) bitDepth(1) pb/mb/kb(3) channels(1)
        // maxRun(2) maxFrameBytes(4) avgBitRate(4) sampleRate(4).
        let mut alac_body = vec![0u8; 28];
        alac_body[16..18].copy_from_slice(&2u16.to_be_bytes());
        alac_body[24..28].copy_from_slice(&(44100u32 << 16).to_be_bytes());
        let mut config_body = vec![0u8; 24];
        config_body[5] = 16; // bit depth
        config_body[9] = 2; // channels
        config_body[16..20].copy_from_slice(&900_000u32.to_be_bytes());
        config_body[20..24].copy_from_slice(&48_000u32.to_be_bytes());
        alac_body.extend_from_slice(&full_bx(b"alac", 0, 0, &config_body));

        let file = wrap_single_audio_track(bx(b"alac", &alac_body));
        let info = parse_mp4(&file).unwrap();
        let track = &info.tracks[0];
        assert_eq!(track.codec_label, "ALAC");
        let audio = track.audio.as_ref().unwrap();
        assert_eq!((audio.channels, audio.sample_rate), (2, 48_000));
        assert_eq!(track.avg_bitrate, Some(900_000));

        // HE-AAC (SBR): AOT 5, core 22050 Hz, extension
        // (output) 44100 Hz, stereo, core AOT 2.
        let dsi = descriptor(0x05, &[0x2B, 0x92, 0x08]);
        let mut decoder_config = vec![0x40, 0x15];
        decoder_config.extend_from_slice(&[0, 0x10, 0]);
        decoder_config.extend_from_slice(&128_000u32.to_be_bytes());
        decoder_config.extend_from_slice(&64_000u32.to_be_bytes());
        decoder_config.extend_from_slice(&dsi);
        let mut es = vec![0, 1, 0];
        es.extend_from_slice(&descriptor(0x04, &decoder_config));
        let he_esds = full_bx(b"esds", 0, 0, &descriptor(0x03, &es));
        let mut entry_body = vec![0u8; 28];
        entry_body[16..18].copy_from_slice(&2u16.to_be_bytes());
        entry_body[24..28].copy_from_slice(&(22050u32 << 16).to_be_bytes());
        entry_body.extend_from_slice(&he_esds);
        let file = wrap_single_audio_track(bx(b"mp4a", &entry_body));
        let info = parse_mp4(&file).unwrap();
        let track = &info.tracks[0];
        assert_eq!(track.codec_label, "HE-AAC");
        let audio = track.audio.as_ref().unwrap();
        assert_eq!(audio.sample_rate, 44_100, "extension rate wins");
        assert_eq!(audio.entry_sample_rate, 22_050);
        let esds = track.esds.as_ref().unwrap();
        assert_eq!(esds.audio_object_type, Some(5));
        assert_eq!(esds.core_audio_object_type, Some(2));
    }

    #[test]
    fn hvc1_profile_and_dims() {
        let mut body = vec![0u8; 78];
        body[24..26].copy_from_slice(&3840u16.to_be_bytes());
        body[26..28].copy_from_slice(&2160u16.to_be_bytes());
        body[74..76].copy_from_slice(&0x18u16.to_be_bytes());
        // hvcC: version, main-tier Main 10 (profile_idc 2),
        // compatibility, constraints, level 5.1 (153/30).
        let mut hvcc = vec![1u8, 0x02];
        hvcc.extend_from_slice(&[0; 4]);
        hvcc.extend_from_slice(&[0; 6]);
        hvcc.push(153);
        body.extend_from_slice(&bx(b"hvcC", &hvcc));
        let mut track = blank_track();
        track.handler = "vide".to_string();
        parse_visual_entry(&body, &mut track).unwrap();
        let dims = track.video.as_ref().unwrap();
        assert_eq!((dims.width, dims.height), (3840, 2160));
        assert_eq!(
            track.codec_profile.as_deref(),
            Some("Main 10 profile, main tier, level 5.1")
        );
    }

    fn wrap_single_audio_track(entry: Vec<u8>) -> Vec<u8> {
        let mut ftyp_body = b"M4A ".to_vec();
        ftyp_body.extend_from_slice(&0u32.to_be_bytes());
        ftyp_body.extend_from_slice(b"M4A ");
        let ftyp = bx(b"ftyp", &ftyp_body);
        let stbl = bx(
            b"stbl",
            &[stsd(entry), stts(&[(10, 4096)]), stsz_const(64, 10)].concat(),
        );
        let minf = bx(b"minf", &stbl);
        let mdia = bx(
            b"mdia",
            &[
                mdhd(44_100, 44_100, "eng"),
                hdlr(b"soun", "SoundHandler"),
                minf,
            ]
            .concat(),
        );
        let trak = bx(b"trak", &[tkhd(1, 1000, 0, 0), mdia].concat());
        let moov = bx(b"moov", &[mvhd(1000, 1000), trak].concat());
        [ftyp, moov].concat()
    }

    #[test]
    fn malformed_inputs_are_refused_not_panicked() {
        assert!(parse_mp4(&[]).is_err());
        assert!(parse_mp4(b"not a media file at all").is_err());
        assert!(parse_mp4(&[0u8; 64]).is_err());

        let good = sample_m4a();
        // Every truncation: either a clean error, or (only
        // once moov is complete) a probe with real metadata.
        for cut in 0..good.len() {
            if let Ok(info) = parse_mp4(&good[..cut]) {
                assert_eq!(
                    info.metadata.title.as_deref(),
                    Some("Blue in Green"),
                    "truncation at {cut} half-parsed"
                );
            }
        }
        // Deterministic byte-flip fuzz: never panic.
        let mut state = 0x1234_5678u32;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        for _ in 0..2000 {
            let mut mutated = good.clone();
            for _ in 0..4 {
                let at = (next() as usize) % mutated.len();
                mutated[at] = next() as u8;
            }
            let _ = parse_mp4(&mutated);
        }
    }

    #[test]
    fn corrupt_boxes_are_named() {
        // ftyp brands not a multiple of 4.
        let mut bad_ftyp = bx(b"ftyp", b"isom\x00\x00\x02\x00iso");
        bad_ftyp.extend(sample_m4a());
        match parse_mp4(&bad_ftyp) {
            Err(Mp4Error::Invalid(m)) => assert!(m.contains("ftyp"), "{m}"),
            other => panic!("expected ftyp error, got {other:?}"),
        }
        // Box smaller than its header.
        let mut tiny = 4u32.to_be_bytes().to_vec();
        tiny.extend_from_slice(b"ftyp");
        assert!(parse_mp4(&tiny).is_err());
        // Largesize claiming past the buffer for moov.
        let mut huge = Vec::new();
        huge.extend_from_slice(&1u32.to_be_bytes());
        huge.extend_from_slice(b"moov");
        huge.extend_from_slice(&u64::MAX.to_be_bytes());
        match parse_mp4(&huge) {
            Err(Mp4Error::Invalid(m)) => assert!(m.contains("moov"), "{m}"),
            other => panic!("expected moov truncation, got {other:?}"),
        }
        // Duplicate moov.
        let mut dup = sample_m4a();
        let moov_at = 28;
        let moov_len = u32::from_be_bytes([
            dup[moov_at],
            dup[moov_at + 1],
            dup[moov_at + 2],
            dup[moov_at + 3],
        ]) as usize;
        let moov = dup[moov_at..moov_at + moov_len].to_vec();
        dup.extend_from_slice(&moov);
        match parse_mp4(&dup) {
            Err(Mp4Error::Invalid(m)) => assert!(m.contains("duplicate moov"), "{m}"),
            other => panic!("expected duplicate moov, got {other:?}"),
        }
        // Child box claiming past its parent (corrupt mvhd size).
        let mut corrupt = sample_m4a();
        let mvhd_size_at = moov_at + 8;
        corrupt[mvhd_size_at..mvhd_size_at + 4].copy_from_slice(&0xFFFF_FFF0u32.to_be_bytes());
        assert!(parse_mp4(&corrupt).is_err());
    }

    #[test]
    fn esds_descriptor_overrun_is_refused() {
        // mp4a entry whose esds descriptor claims too much.
        let mut entry_body = vec![0u8; 28];
        entry_body[16..18].copy_from_slice(&2u16.to_be_bytes());
        entry_body[24..28].copy_from_slice(&(44100u32 << 16).to_be_bytes());
        let bad_esds = full_bx(b"esds", 0, 0, &[0x03, 0x7F, 0, 1, 0]);
        entry_body.extend_from_slice(&bad_esds);
        let file = wrap_single_audio_track(bx(b"mp4a", &entry_body));
        match parse_mp4(&file) {
            Err(Mp4Error::Invalid(m)) => assert!(m.contains("esds"), "{m}"),
            other => panic!("expected esds error, got {other:?}"),
        }
    }

    #[test]
    fn looks_like_isobmff_magic() {
        assert!(looks_like_isobmff(&sample_m4a()));
        assert!(looks_like_isobmff(&sample_mp4()));
        assert!(!looks_like_isobmff(b"ID3 not mp4"));
        assert!(!looks_like_isobmff(&[]));
    }
}
