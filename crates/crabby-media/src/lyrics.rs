//! Sidecar lyrics: LRC (synced) and plain-text `.lrc`/`.txt`
//! next to the audio file, same stem. Parsing is capped and
//! tolerant: malformed timestamps degrade that line to plain
//! text instead of failing the sheet. Embedded lyrics tags
//! (ID3 USLT / Vorbis LYRICS) are not read yet — stated limit,
//! sidecar only.

use std::path::{Path, PathBuf};

pub const MAX_LYRIC_LINES: usize = 2000;
/// Per-line stamp cap: a line repeating one chorus stamp a
/// few times is real; thousands of stamps on one line is a
/// flood that must not allocate unboundedly.
const MAX_STAMPS_PER_LINE: usize = 64;
const MAX_LYRIC_TEXT_CHARS: usize = 4096;
const MAX_LYRIC_META_CHARS: usize = 512;

fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct LyricLine {
    /// Seconds from track start; `None` for plain/unsynced.
    pub at_secs: Option<f64>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
    pub title: Option<String>,
    pub artist: Option<String>,
    /// Global `[offset:+ms]` shift already applied to times.
    pub offset_ms: i64,
}

impl Lyrics {
    pub fn is_synced(&self) -> bool {
        self.lines.iter().any(|l| l.at_secs.is_some())
    }
    /// Index of the active line at `position_secs` (last synced
    /// line at or before it), for highlight/scroll.
    pub fn active_index(&self, position_secs: f64) -> Option<usize> {
        let mut active = None;
        for (i, l) in self.lines.iter().enumerate() {
            match l.at_secs {
                Some(t) if t <= position_secs => active = Some(i),
                Some(_) => break,
                None => {}
            }
        }
        active
    }
}

fn parse_timestamp(tag: &str) -> Option<f64> {
    // [mm:ss.xx] or [mm:ss], strict digits: float
    // expressions ("1.5:30", "1e2:00") are not stamps.
    let (mm, rest) = tag.split_once(':')?;
    let mm = mm.trim();
    let rest = rest.trim();
    if mm.is_empty()
        || !mm.bytes().all(|b| b.is_ascii_digit())
        || rest.is_empty()
        || !rest.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || rest.matches('.').count() > 1
    {
        return None;
    }
    // Seconds fraction needs digits on both sides of the
    // dot: "[00:.50]" and "[00:05.]" are not stamps.
    if let Some((int, frac)) = rest.split_once('.') {
        if int.is_empty() || frac.is_empty() {
            return None;
        }
    }
    let mins: f64 = mm.parse().ok()?;
    let secs: f64 = rest.parse().ok()?;
    if !(0.0..=599.0).contains(&mins) || !(0.0..60.0).contains(&secs) {
        return None;
    }
    Some(mins * 60.0 + secs)
}

/// `[offset:+ms]`: signed integer milliseconds, clamped to
/// ±60 s. A magnitude past i64 range clamps like any other
/// large offset instead of parse-failing to zero; non-digit
/// junk is no offset.
fn parse_offset_ms(v: &str) -> i64 {
    let (sign, digits) = match v.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1i64, v.strip_prefix('+').unwrap_or(v)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    let mut magnitude: i64 = 0;
    for b in digits.bytes() {
        magnitude = magnitude
            .saturating_mul(10)
            .saturating_add((b - b'0') as i64)
            .min(60_000);
    }
    sign * magnitude
}

pub fn parse_lrc(text: &str) -> Lyrics {
    let mut out = Lyrics::default();
    let mut offset_ms: i64 = 0;
    for raw in text.lines().take(MAX_LYRIC_LINES * 2) {
        let mut rest = raw.trim();
        let mut stamps = Vec::new();
        while rest.starts_with('[') {
            // Linear overall: each search either consumes
            // past the ']' it found or breaks the loop.
            let Some(end) = rest.find(']') else { break };
            let tag = &rest[1..end];
            if let Some(t) = parse_timestamp(tag) {
                if stamps.len() < MAX_STAMPS_PER_LINE {
                    stamps.push(t);
                }
            } else if let Some((k, v)) = tag.split_once(':') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "ti" => out.title = Some(cap_chars(v.trim(), MAX_LYRIC_META_CHARS)),
                    "ar" => out.artist = Some(cap_chars(v.trim(), MAX_LYRIC_META_CHARS)),
                    "offset" => offset_ms = parse_offset_ms(v.trim()),
                    _ => {}
                }
            }
            rest = rest[end + 1..].trim_start();
        }
        if rest.is_empty() && stamps.is_empty() {
            continue;
        }
        if stamps.is_empty() {
            if out.lines.len() < MAX_LYRIC_LINES {
                out.lines.push(LyricLine {
                    at_secs: None,
                    text: cap_chars(rest, MAX_LYRIC_TEXT_CHARS),
                });
            }
        } else {
            for t in stamps {
                if out.lines.len() < MAX_LYRIC_LINES {
                    out.lines.push(LyricLine {
                        at_secs: Some(t),
                        text: cap_chars(rest, MAX_LYRIC_TEXT_CHARS),
                    });
                }
            }
        }
    }
    out.offset_ms = offset_ms;
    if offset_ms != 0 {
        let shift = offset_ms as f64 / 1000.0;
        for l in &mut out.lines {
            if let Some(t) = &mut l.at_secs {
                *t = (*t + shift).max(0.0);
            }
        }
    }
    // Synced lines sort by time; plain lines keep place when
    // the sheet is unsynced (stable sort on synced subset
    // only matters for mixed sheets, which sort synced first
    // by time and keep plain lines after their neighbours is
    // not well-defined — full stable sort with None = +inf
    // would reorder plain sheets, so only sort if synced).
    if out.is_synced() {
        out.lines.sort_by(|a, b| {
            a.at_secs
                .unwrap_or(f64::INFINITY)
                .partial_cmp(&b.at_secs.unwrap_or(f64::INFINITY))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    out
}

/// Candidate sidecar paths for a track (`.lrc` first).
pub fn sidecar_candidates(track_path: &Path) -> Vec<PathBuf> {
    ["lrc", "txt"]
        .iter()
        .map(|ext| track_path.with_extension(ext))
        .collect()
}

/// Load sidecar lyrics if present. Missing/unreadable/over-cap
/// files return `None` (lyrics are optional, never an error
/// that blocks playback).
pub fn load_sidecar(track_path: &Path) -> Option<Lyrics> {
    for cand in sidecar_candidates(track_path) {
        // Same planted-symlink refusal as subtitle/cover
        // sidecars: lyrics must be a regular file beside
        // the track.
        match std::fs::symlink_metadata(&cand) {
            Ok(m) if m.file_type().is_file() => {}
            _ => continue,
        }
        if let Ok(text) =
            crate::bounded::read_text_capped(&cand, crate::bounded::MAX_SUBTITLE_FILE_BYTES)
        {
            let lyrics = parse_lrc(&text);
            if !lyrics.lines.is_empty() {
                return Some(lyrics);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lrc_synced_multi_stamp_offset_and_metadata() {
        let l = parse_lrc("[ti:Song]\n[ar:Band]\n[offset:+500]\n[00:01.00]first\n[00:03.50][00:10.00]chorus\nplain line\n[99:99.99]bad stamp stays text\n");
        assert_eq!(l.title.as_deref(), Some("Song"));
        assert_eq!(l.artist.as_deref(), Some("Band"));
        assert!(l.is_synced());
        assert_eq!(l.lines[0].at_secs, Some(1.5));
        assert_eq!(l.active_index(4.2), Some(1));
        assert_eq!(l.active_index(0.5), None);
        assert!(l.lines.iter().filter(|x| x.text == "chorus").count() == 2);
    }
    #[test]
    fn plain_text_sheet_keeps_order() {
        let l = parse_lrc("one\ntwo\nthree\n");
        assert!(!l.is_synced());
        assert_eq!(l.lines[1].text, "two");
        assert_eq!(l.active_index(100.0), None);
    }
    #[test]
    fn sidecar_candidates_same_stem() {
        let c = sidecar_candidates(Path::new("/m/song.flac"));
        assert_eq!(c[0], PathBuf::from("/m/song.lrc"));
        assert_eq!(c[1], PathBuf::from("/m/song.txt"));
    }
}
