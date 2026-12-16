//! Track model, media-kind classification, and metadata extraction.
//!
//! Tag parsing reuses the explorer's own preview parsers
//! (`crabby_core::preview::parse_id3v2` / `parse_flac`, read-only).
//! Duration is the one field those parsers do not surface, so this
//! module adds small, defensive, spec-based duration readers of its
//! own: ID3 `TLEN`, FLAC STREAMINFO (total samples / sample rate),
//! WAV RIFF (`data` size / byte rate), Ogg final granule (via
//! [`crate::ogg`], which also supplies Vorbis-comment/OpusTags
//! tags), and MP4/MOV `mvhd`
//! (duration / timescale). Truncated or hostile input yields `None`,
//! never a panic.

use std::path::{Path, PathBuf};

use crate::subtitles::SubtitleTrack;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Audio,
    Video,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Audio => "Audio",
            MediaKind::Video => "Video",
        }
    }
}

/// Extensions Crabby Media treats as playable audio (lowercase, no dot).
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "wave", "ogg", "oga", "opus", "m4a", "aac", "wma", "aiff", "aif", "ape",
    "wv", "mpc", "mid", "midi",
];

/// Extensions Crabby Media treats as playable video (lowercase, no dot).
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "avi", "mov", "wmv", "flv", "mpg", "mpeg", "m2ts", "mts", "ts",
    "3gp", "ogv",
];

/// Classify a path by extension (case-insensitive). `None` = not media.
pub fn classify_path(path: &Path) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    classify_extension(&ext)
}

pub fn classify_extension(ext: &str) -> Option<MediaKind> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    if AUDIO_EXTENSIONS.contains(&ext.as_str()) {
        Some(MediaKind::Audio)
    } else if VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

pub fn is_media_path(path: &Path) -> bool {
    classify_path(path).is_some()
}

/// One library item. `id` is stable within a `Library` (assigned at
/// scan/insert time, never reused), so playlists and the queue can
/// reference tracks without holding paths.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: u64,
    pub path: PathBuf,
    pub kind: MediaKind,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: Option<u32>,
    pub track_no: Option<u32>,
    /// Seconds. `None` when no parser could determine it (common for
    /// MP3 without TLEN, MKV/WebM in P1) — the UI shows `--:--`.
    pub duration_secs: Option<f64>,
    pub size_bytes: u64,
    /// Sidecar/embedded subtitle tracks discovered for this item.
    pub subtitles: Vec<SubtitleTrack>,
}

impl Track {
    /// A track with only filename-derived metadata (no file read).
    pub fn from_path(id: u64, path: PathBuf, size_bytes: u64) -> Option<Self> {
        let kind = classify_path(&path)?;
        let (title, artist, track_no) = title_from_filename(&path);
        Some(Self {
            id,
            path,
            kind,
            title,
            artist,
            album: String::new(),
            genre: String::new(),
            year: None,
            track_no,
            duration_secs: None,
            size_bytes,
            subtitles: Vec::new(),
        })
    }

    /// Read tags + duration from the file itself, falling back to the
    /// filename for anything the tags do not provide.
    pub fn probe(id: u64, path: PathBuf, size_bytes: u64) -> Option<Self> {
        let mut track = Self::from_path(id, path, size_bytes)?;
        let head = read_head(&track.path, 4 * 1024 * 1024).unwrap_or_default();
        track.apply_tags(&head);
        track.duration_secs = duration_from_bytes(&head, &track.path);
        Some(track)
    }

    /// Overlay ID3v2 / FLAC-Vorbis fields (via crabby-core preview
    /// parsers) or Ogg Vorbis-comment/OpusTags fields (via
    /// [`crate::ogg`]) onto filename-derived defaults. Empty tag
    /// fields never clobber a filename value.
    pub fn apply_tags(&mut self, head: &[u8]) {
        if head.starts_with(b"OggS") {
            if let Some(info) = crate::ogg::probe_ogg_head(head) {
                let set = |slot: &mut String, keys: &[&str]| {
                    for key in keys {
                        if let Some(v) = info.tag(key) {
                            if !v.is_empty() {
                                *slot = v.to_string();
                                return;
                            }
                        }
                    }
                };
                set(&mut self.title, &["TITLE"]);
                set(&mut self.artist, &["ARTIST", "ALBUMARTIST"]);
                set(&mut self.album, &["ALBUM"]);
                set(&mut self.genre, &["GENRE"]);
                if let Some(v) = info.tag("DATE").or_else(|| info.tag("YEAR")) {
                    self.year = v.get(..4).and_then(|y| y.parse().ok()).or(self.year);
                }
                if let Some(v) = info.tag("TRACKNUMBER") {
                    self.track_no = v
                        .split('/')
                        .next()
                        .and_then(|n| n.trim().parse().ok())
                        .or(self.track_no);
                }
            }
            return;
        }
        let meta = if head.starts_with(b"ID3") {
            crabby_core::preview::parse_id3v2(head)
        } else if head.starts_with(b"fLaC") {
            crabby_core::preview::parse_flac(head)
        } else {
            None
        };
        let Some(meta) = meta else { return };
        if let Some(v) = meta.get("Title") {
            self.title = v.to_string();
        }
        if let Some(v) = meta.get("Artist") {
            self.artist = v.to_string();
        }
        if let Some(v) = meta.get("Album") {
            self.album = v.to_string();
        }
        if let Some(v) = meta.get("Genre") {
            self.genre = v.to_string();
        }
        if let Some(v) = meta.get("Year") {
            self.year = v.get(..4).and_then(|y| y.parse().ok()).or(self.year);
        }
        if let Some(v) = meta.get("Track") {
            // "3" or "3/12"
            self.track_no = v
                .split('/')
                .next()
                .and_then(|n| n.trim().parse().ok())
                .or(self.track_no);
        }
    }

    pub fn display_artist(&self) -> &str {
        if self.artist.is_empty() {
            "Unknown artist"
        } else {
            &self.artist
        }
    }

    pub fn display_album(&self) -> &str {
        if self.album.is_empty() {
            "Unknown album"
        } else {
            &self.album
        }
    }

    pub fn duration_label(&self) -> String {
        format_duration(self.duration_secs)
    }
}

/// `3:07`, `1:02:03`, or `--:--` when unknown.
pub fn format_duration(secs: Option<f64>) -> String {
    let Some(secs) = secs.filter(|s| s.is_finite() && *s >= 0.0) else {
        return "--:--".to_string();
    };
    let total = secs.round() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Filename heuristics: strip a leading track number (`03 - `, `03.`,
/// `03_`), then split `Artist - Title` when present. Underscores
/// become spaces. Returns (title, artist, track_no).
pub fn title_from_filename(path: &Path) -> (String, String, Option<u32>) {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut rest = stem.replace('_', " ");
    let mut track_no = None;
    // Leading "NN" followed by a separator.
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() && digits.len() <= 3 {
        let after = rest[digits.len()..].trim_start_matches([' ', '-', '.', ')']);
        if after.len() < rest.len() && !after.is_empty() {
            track_no = digits.parse().ok();
            rest = after.to_string();
        }
    }
    if let Some((artist, title)) = rest.split_once(" - ") {
        let (artist, title) = (artist.trim(), title.trim());
        if !artist.is_empty() && !title.is_empty() {
            return (title.to_string(), artist.to_string(), track_no);
        }
    }
    let title = rest.trim().to_string();
    (
        if title.is_empty() {
            "Untitled".to_string()
        } else {
            title
        },
        String::new(),
        track_no,
    )
}

fn read_head(path: &Path, max: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; max];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(buf)
}

/// Best-effort duration from leading bytes, dispatched on magic.
/// MP4 `mvhd` can sit past the head window in non-faststart files;
/// that yields `None` in P1 rather than a full box walk of the file.
pub fn duration_from_bytes(data: &[u8], path: &Path) -> Option<f64> {
    if data.starts_with(b"fLaC") {
        return flac_duration(data);
    }
    if data.starts_with(b"ID3") {
        return id3_tlen_duration(data);
    }
    if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WAVE".as_slice()) {
        return wav_duration(data);
    }
    if data.starts_with(b"OggS") {
        // Granule duration, only when EOS is inside the window
        // (a truncated head must not under-report track length).
        return crate::ogg::probe_ogg_head(data).and_then(|info| info.duration_secs);
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "m4a") {
        return mp4_duration(data);
    }
    if ext == "avi" {
        return avi_duration(data);
    }
    None
}

/// FLAC STREAMINFO: sample rate (20 bits) + total samples (36 bits).
pub fn flac_duration(data: &[u8]) -> Option<f64> {
    if !data.starts_with(b"fLaC") {
        return None;
    }
    let mut pos = 4usize;
    loop {
        let header = *data.get(pos)?;
        let last = header & 0x80 != 0;
        let block_type = header & 0x7F;
        let len = ((data.get(pos + 1).copied()? as usize) << 16)
            | ((data.get(pos + 2).copied()? as usize) << 8)
            | (data.get(pos + 3).copied()? as usize);
        let body = data.get(pos + 4..pos + 4 + len)?;
        if block_type == 0 && body.len() >= 18 {
            let rate =
                ((body[10] as u64) << 12) | ((body[11] as u64) << 4) | ((body[12] as u64) >> 4);
            let total = (((body[13] & 0x0F) as u64) << 32)
                | ((body[14] as u64) << 24)
                | ((body[15] as u64) << 16)
                | ((body[16] as u64) << 8)
                | (body[17] as u64);
            if rate > 0 && total > 0 {
                return Some(total as f64 / rate as f64);
            }
            return None;
        }
        pos += 4 + len;
        if last {
            return None;
        }
    }
}

/// ID3v2 `TLEN` frame: track length in milliseconds, as text.
pub fn id3_tlen_duration(data: &[u8]) -> Option<f64> {
    if !data.starts_with(b"ID3") || data.len() < 10 {
        return None;
    }
    let major = data[3];
    if major != 3 && major != 4 {
        return None;
    }
    let tag_size = ((data[6] as usize & 0x7F) << 21)
        | ((data[7] as usize & 0x7F) << 14)
        | ((data[8] as usize & 0x7F) << 7)
        | (data[9] as usize & 0x7F);
    let end = (10 + tag_size).min(data.len());
    let mut pos = 10usize;
    while pos + 10 <= end {
        let id = &data[pos..pos + 4];
        if id[0] == 0 {
            break;
        }
        let size = if major == 4 {
            ((data[pos + 4] as usize & 0x7F) << 21)
                | ((data[pos + 5] as usize & 0x7F) << 14)
                | ((data[pos + 6] as usize & 0x7F) << 7)
                | (data[pos + 7] as usize & 0x7F)
        } else {
            u32::from_be_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
                as usize
        };
        let body = data.get(pos + 10..pos + 10 + size)?;
        if id == b"TLEN" && !body.is_empty() {
            // Encoding byte + ASCII/UTF-8 digits (TLEN is numeric).
            let text: String = body[1..]
                .iter()
                .filter(|b| b.is_ascii_digit())
                .map(|b| *b as char)
                .collect();
            if let Ok(ms) = text.parse::<f64>() {
                if ms > 0.0 {
                    return Some(ms / 1000.0);
                }
            }
            return None;
        }
        pos += 10 + size;
    }
    None
}

/// WAV: walk RIFF chunks for `fmt ` byte rate and `data` size.
pub fn wav_duration(data: &[u8]) -> Option<f64> {
    if data.len() < 12 || !data.starts_with(b"RIFF") {
        return None;
    }
    let le32 = |off: usize| -> Option<u32> {
        let b = data.get(off..off + 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let mut byte_rate: Option<u32> = None;
    let mut data_len: Option<u32> = None;
    let mut pos = 12usize;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = le32(pos + 4)? as usize;
        let body_start = pos + 8;
        match id {
            b"fmt " => {
                // byte rate is fmt body offset 8
                byte_rate = le32(body_start + 8);
            }
            b"data" => {
                data_len = Some(size as u32);
                break;
            }
            _ => {}
        }
        // Chunks are word-aligned.
        pos = body_start + size + (size % 2);
    }
    match (byte_rate, data_len) {
        (Some(rate), Some(len)) if rate > 0 => Some(len as f64 / rate as f64),
        _ => None,
    }
}

/// AVI: `avih` microseconds-per-frame x total frames, from the
/// head window (the header sits at the front of the file).
pub fn avi_duration(data: &[u8]) -> Option<f64> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"AVI " {
        return None;
    }
    let idx = data.windows(4).position(|w| w == b"avih")?;
    let body = data.get(idx + 8..idx + 8 + 20)?;
    let le32 =
        |off: usize| u32::from_le_bytes([body[off], body[off + 1], body[off + 2], body[off + 3]]);
    let usec_per_frame = le32(0) as f64;
    let total_frames = le32(16) as f64;
    if usec_per_frame > 0.0 && total_frames > 0.0 {
        Some(usec_per_frame * total_frames / 1_000_000.0)
    } else {
        None
    }
}

/// MP4/MOV: find `mvhd` inside the head window; version 0 and 1.
pub fn mp4_duration(data: &[u8]) -> Option<f64> {
    let idx = data.windows(4).position(|w| w == b"mvhd")?;
    let body = data.get(idx + 4..)?;
    let version = *body.first()?;
    let be32 = |off: usize| -> Option<u32> {
        let b = body.get(off..off + 4)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let be64 = |off: usize| -> Option<u64> {
        let b = body.get(off..off + 8)?;
        Some(u64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    };
    // body: version/flags(4), then created/modified, timescale, duration.
    let (timescale, duration) = if version == 1 {
        (be32(4 + 16)? as u64, be64(4 + 20)?)
    } else {
        (be32(4 + 8)? as u64, be32(4 + 12)? as u64)
    };
    if timescale == 0 || duration == 0 {
        return None;
    }
    Some(duration as f64 / timescale as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_extensions_case_insensitive() {
        assert_eq!(classify_extension("MP3"), Some(MediaKind::Audio));
        assert_eq!(classify_extension(".flac"), Some(MediaKind::Audio));
        assert_eq!(classify_extension("mkv"), Some(MediaKind::Video));
        assert_eq!(classify_extension("txt"), None);
        assert_eq!(
            classify_path(Path::new("/music/Song.FLAC")),
            Some(MediaKind::Audio)
        );
        assert_eq!(classify_path(Path::new("/music/noext")), None);
    }

    #[test]
    fn filename_title_artist_track_number() {
        let (t, a, n) = title_from_filename(Path::new("03 - Nina Simone - Feeling Good.mp3"));
        // First " - " splits artist/title after the track number strip:
        // "Nina Simone - Feeling Good" -> artist Nina Simone.
        assert_eq!(
            (t.as_str(), a.as_str(), n),
            ("Feeling Good", "Nina Simone", Some(3))
        );
        let (t, a, n) = title_from_filename(Path::new("Blue_in_Green.flac"));
        assert_eq!((t.as_str(), a.as_str(), n), ("Blue in Green", "", None));
        let (t, _, n) = title_from_filename(Path::new("12. So What.mp3"));
        assert_eq!((t.as_str(), n), ("So What", Some(12)));
    }

    #[test]
    fn format_durations() {
        assert_eq!(format_duration(None), "--:--");
        assert_eq!(format_duration(Some(187.4)), "3:07");
        assert_eq!(format_duration(Some(3723.0)), "1:02:03");
        assert_eq!(format_duration(Some(f64::NAN)), "--:--");
    }

    fn id3_with_tlen(ms: &str) -> Vec<u8> {
        // ID3v2.3, one TLEN frame (UTF-8 encoding byte 3).
        let mut frame = b"TLEN".to_vec();
        let body_len = 1 + ms.len();
        frame.extend_from_slice(&(body_len as u32).to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.push(3);
        frame.extend_from_slice(ms.as_bytes());
        let mut data = b"ID3".to_vec();
        data.extend_from_slice(&[3, 0, 0]);
        let size = frame.len();
        data.extend_from_slice(&[
            ((size >> 21) & 0x7F) as u8,
            ((size >> 14) & 0x7F) as u8,
            ((size >> 7) & 0x7F) as u8,
            (size & 0x7F) as u8,
        ]);
        data.extend_from_slice(&frame);
        data
    }

    #[test]
    fn id3_tlen_duration_parsed() {
        assert_eq!(id3_tlen_duration(&id3_with_tlen("187000")), Some(187.0));
        assert_eq!(id3_tlen_duration(b"ID3"), None);
        assert_eq!(id3_tlen_duration(b"not a tag at all"), None);
    }

    #[test]
    fn flac_streaminfo_duration() {
        // fLaC + STREAMINFO (last block, type 0, len 34):
        // rate 44100, total samples 44100*200 = 8_820_000.
        let mut body = vec![0u8; 34];
        let rate: u32 = 44100;
        body[10] = (rate >> 12) as u8;
        body[11] = (rate >> 4) as u8;
        body[12] = ((rate & 0xF) << 4) as u8; // + channels/bps zero bits
        let total: u64 = 8_820_000;
        body[13] = ((total >> 32) & 0xF) as u8;
        body[14] = (total >> 24) as u8;
        body[15] = (total >> 16) as u8;
        body[16] = (total >> 8) as u8;
        body[17] = total as u8;
        let mut data = b"fLaC".to_vec();
        data.push(0x80);
        data.extend_from_slice(&[0, 0, 34]);
        data.extend_from_slice(&body);
        assert_eq!(flac_duration(&data), Some(200.0));
        assert_eq!(flac_duration(b"fLaC"), None);
    }

    #[test]
    fn wav_and_mp4_durations() {
        // WAV: fmt byte_rate 176400, data 176400*10 bytes -> 10s.
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&0u32.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        let mut fmt = vec![0u8; 16];
        fmt[8..12].copy_from_slice(&176400u32.to_le_bytes());
        wav.extend_from_slice(&fmt);
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(1764000u32).to_le_bytes());
        assert_eq!(wav_duration(&wav), Some(10.0));

        // MP4 mvhd v0: timescale 600, duration 72000 -> 120s.
        let mut mp4 = vec![0u8; 8];
        mp4.extend_from_slice(b"mvhd");
        mp4.extend_from_slice(&[0, 0, 0, 0]); // version/flags
        mp4.extend_from_slice(&0u32.to_be_bytes()); // created
        mp4.extend_from_slice(&0u32.to_be_bytes()); // modified
        mp4.extend_from_slice(&600u32.to_be_bytes());
        mp4.extend_from_slice(&72000u32.to_be_bytes());
        assert_eq!(mp4_duration(&mp4), Some(120.0));
        assert_eq!(mp4_duration(b"junk"), None);
    }

    #[test]
    fn ogg_tags_and_duration_from_head() {
        use crate::ogg::test_fixtures::*;
        let id = vorbis_id(2, 44_100);
        let mut comment = b"\x03vorbis".to_vec();
        comment.extend(comment_body(
            "crabby-test",
            &[
                ("TITLE", "Ogg Title"),
                ("ARTIST", "Ogg Artist"),
                ("ALBUM", "Ogg Album"),
                ("DATE", "2024-05-01"),
                ("TRACKNUMBER", "7/12"),
            ],
            true,
        ));
        let mut data = packet_page(7, 0, BOS, 0, &[&id]);
        data.extend(packet_page(7, 1, 0, 0, &[&comment]));
        data.extend(packet_page(7, 2, EOS, 132_300, &[&[0u8; 10]]));

        let mut track =
            Track::from_path(1, PathBuf::from("unknown.ogg"), data.len() as u64).unwrap();
        track.apply_tags(&data);
        assert_eq!(track.title, "Ogg Title");
        assert_eq!(track.artist, "Ogg Artist");
        assert_eq!(track.album, "Ogg Album");
        assert_eq!(track.year, Some(2024));
        assert_eq!(track.track_no, Some(7));
        assert_eq!(
            duration_from_bytes(&data, &track.path),
            Some(3.0),
            "132300 frames at 44.1 kHz"
        );
    }

    #[test]
    fn apply_tags_overlays_filename_defaults() {
        // Build an ID3v2.3 with TIT2/TPE1 via crabby-core's parser.
        let frame = |id: &[u8; 4], text: &str| {
            let mut f = id.to_vec();
            f.extend_from_slice(&((1 + text.len()) as u32).to_be_bytes());
            f.extend_from_slice(&[0, 0, 3]);
            f.extend_from_slice(text.as_bytes());
            f
        };
        let mut frames = frame(b"TIT2", "So What");
        frames.extend(frame(b"TPE1", "Miles Davis"));
        frames.extend(frame(b"TRCK", "1/5"));
        let mut data = b"ID3".to_vec();
        data.extend_from_slice(&[3, 0, 0]);
        let size = frames.len();
        data.extend_from_slice(&[
            ((size >> 21) & 0x7F) as u8,
            ((size >> 14) & 0x7F) as u8,
            ((size >> 7) & 0x7F) as u8,
            (size & 0x7F) as u8,
        ]);
        data.extend_from_slice(&frames);
        let mut track = Track::from_path(1, PathBuf::from("/m/unknown.mp3"), 10).expect("audio");
        track.apply_tags(&data);
        assert_eq!(track.title, "So What");
        assert_eq!(track.artist, "Miles Davis");
        assert_eq!(track.track_no, Some(1));
    }
}
