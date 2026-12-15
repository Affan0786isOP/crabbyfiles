//! Subtitle track model: sidecar discovery, SRT/WebVTT cue parsing,
//! and track selection. Embedded-stream extraction (MKV/MP4) is not
//! in P1 — embedded tracks can be represented in the model, but only
//! sidecar files are discovered and parsed today.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubtitleFormat {
    Srt,
    WebVtt,
    Ass,
    Embedded,
}

impl SubtitleFormat {
    pub fn label(self) -> &'static str {
        match self {
            SubtitleFormat::Srt => "SRT",
            SubtitleFormat::WebVtt => "WebVTT",
            SubtitleFormat::Ass => "ASS",
            SubtitleFormat::Embedded => "Embedded",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubtitleTrack {
    /// BCP-47-ish code when known ("en", "es", "pt-BR"), else empty.
    pub language: String,
    /// Human label for menus, e.g. "English (SRT)".
    pub label: String,
    pub format: SubtitleFormat,
    /// Sidecar file, or `None` for an embedded stream.
    pub path: Option<PathBuf>,
    pub forced: bool,
    pub hearing_impaired: bool,
}

impl SubtitleTrack {
    pub fn sidecar(path: PathBuf) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        let format = match ext.as_str() {
            "srt" => SubtitleFormat::Srt,
            "vtt" => SubtitleFormat::WebVtt,
            "ass" | "ssa" => SubtitleFormat::Ass,
            _ => return None,
        };
        let stem = path.file_stem()?.to_string_lossy().into_owned();
        let (language, forced, hi) = parse_sidecar_suffix(&stem);
        let label = if language.is_empty() {
            format!("Subtitles ({})", format.label())
        } else {
            format!("{} ({})", language_name(&language), format.label())
        };
        Some(Self {
            language,
            label,
            format,
            path: Some(path),
            forced,
            hearing_impaired: hi,
        })
    }
}

/// `movie.en.forced`, `movie.pt-BR`, `movie.eng.hi` -> language + flags.
/// Only the trailing dot-segments are inspected, and only short
/// alphabetic ones count as a language code.
fn parse_sidecar_suffix(stem: &str) -> (String, bool, bool) {
    let mut language = String::new();
    let mut forced = false;
    let mut hi = false;
    for part in stem.rsplit('.').take(3) {
        let lower = part.to_ascii_lowercase();
        match lower.as_str() {
            "forced" => forced = true,
            "hi" | "sdh" | "cc" => hi = true,
            _ => {
                if language.is_empty() && is_language_code(part) {
                    language = part.to_string();
                } else {
                    break;
                }
            }
        }
    }
    (language, forced, hi)
}

fn is_language_code(s: &str) -> bool {
    // "en", "eng", "pt-BR", "zh-Hans"
    let mut parts = s.split('-');
    let primary = parts.next().unwrap_or("");
    (2..=3).contains(&primary.len())
        && primary.chars().all(|c| c.is_ascii_alphabetic())
        && parts.all(|p| (2..=4).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphabetic()))
}

pub fn language_name(code: &str) -> String {
    let primary = code.split('-').next().unwrap_or(code).to_ascii_lowercase();
    let name = match primary.as_str() {
        "en" | "eng" => "English",
        "es" | "spa" => "Spanish",
        "fr" | "fra" | "fre" => "French",
        "de" | "deu" | "ger" => "German",
        "pt" | "por" => "Portuguese",
        "it" | "ita" => "Italian",
        "hi" | "hin" => "Hindi",
        "ja" | "jpn" => "Japanese",
        "ko" | "kor" => "Korean",
        "zh" | "zho" | "chi" => "Chinese",
        "ar" | "ara" => "Arabic",
        "ru" | "rus" => "Russian",
        _ => return code.to_string(),
    };
    if code.contains('-') {
        format!("{name} ({code})")
    } else {
        name.to_string()
    }
}

/// Find sidecars for a media file in its directory: same stem, or
/// stem + `.lang[.forced|.hi]`, with a subtitle extension.
pub fn discover_sidecars(media_path: &Path) -> Vec<SubtitleTrack> {
    let Some(dir) = media_path.parent() else {
        return Vec::new();
    };
    let Some(stem) = media_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_stem) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
                continue;
            };
            let matches = file_stem == stem
                || file_stem
                    .strip_prefix(&stem)
                    .map(|rest| rest.starts_with('.'))
                    .unwrap_or(false);
            if matches {
                if let Some(track) = SubtitleTrack::sidecar(path) {
                    out.push(track);
                }
            }
        }
    }
    // Plain sidecar first, then by language; forced tracks last.
    out.sort_by(|a, b| {
        (a.forced, a.language.clone(), a.label.clone()).cmp(&(
            b.forced,
            b.language.clone(),
            b.label.clone(),
        ))
    });
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
}

/// Parsed cues for one subtitle track, sorted by start time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CueSheet {
    pub cues: Vec<Cue>,
}

impl CueSheet {
    pub fn parse(format: SubtitleFormat, text: &str) -> Self {
        let mut cues = match format {
            SubtitleFormat::Srt | SubtitleFormat::WebVtt => parse_timed_blocks(text),
            // ASS dialogue parsing is post-P1; represent, don't fake.
            SubtitleFormat::Ass | SubtitleFormat::Embedded => Vec::new(),
        };
        cues.sort_by(|a, b| a.start_secs.partial_cmp(&b.start_secs).unwrap());
        Self { cues }
    }

    pub fn load(track: &SubtitleTrack) -> Option<Self> {
        let path = track.path.as_ref()?;
        let text = std::fs::read_to_string(path).ok()?;
        Some(Self::parse(track.format, &text))
    }

    /// Cue active at `t` (start inclusive, end exclusive).
    pub fn cue_at(&self, t: f64) -> Option<&Cue> {
        // Binary search on start, then check the candidate window.
        let idx = self
            .cues
            .partition_point(|c| c.start_secs <= t)
            .saturating_sub(1);
        self.cues
            .get(idx)
            .filter(|c| t >= c.start_secs && t < c.end_secs)
            .or_else(|| {
                // Overlapping cues: an earlier cue may still be active.
                self.cues[..idx]
                    .iter()
                    .rev()
                    .take(4)
                    .find(|c| t >= c.start_secs && t < c.end_secs)
            })
    }
}

fn parse_timestamp(s: &str) -> Option<f64> {
    // "00:01:23,456" (SRT) or "01:23.456" / "00:01:23.456" (VTT)
    let s = s.trim().replace(',', ".");
    let mut parts = s.split(':');
    let first: f64 = parts.next()?.parse().ok()?;
    match (parts.next(), parts.next()) {
        (Some(m), Some(sec)) => {
            let m: f64 = m.parse().ok()?;
            let sec: f64 = sec.parse().ok()?;
            Some(first * 3600.0 + m * 60.0 + sec)
        }
        (Some(sec), None) => {
            let sec: f64 = sec.parse().ok()?;
            Some(first * 60.0 + sec)
        }
        _ => None,
    }
}

fn parse_timed_blocks(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let normalized = text.replace("\r\n", "\n");
    for block in normalized.split("\n\n") {
        let mut lines = block.lines().map(str::trim).filter(|l| !l.is_empty());
        let Some(first) = lines.next() else { continue };
        if first.starts_with("WEBVTT") || first.starts_with("NOTE") {
            continue;
        }
        // SRT: numeric index line, then timing. VTT: optional cue id.
        let timing = if first.contains("-->") {
            first
        } else {
            match lines.next() {
                Some(l) if l.contains("-->") => l,
                _ => continue,
            }
        };
        let Some((start, rest)) = timing.split_once("-->") else {
            continue;
        };
        let end_token = rest.split_whitespace().next().unwrap_or("");
        let (Some(start_secs), Some(end_secs)) =
            (parse_timestamp(start), parse_timestamp(end_token))
        else {
            continue;
        };
        let text: Vec<&str> = lines.collect();
        if text.is_empty() || end_secs <= start_secs {
            continue;
        }
        cues.push(Cue {
            start_secs,
            end_secs,
            text: strip_markup(&text.join("\n")),
        });
    }
    cues
}

/// Drop simple `<i>...</i>` / `<font ...>` style tags for display.
fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// Which subtitle track (if any) is showing for the current item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SubtitleSelection {
    /// Index into the current track's `subtitles`, `None` = off.
    pub active: Option<usize>,
}

impl SubtitleSelection {
    pub fn off() -> Self {
        Self { active: None }
    }

    /// Pick the best default for a track: preferred language first
    /// (non-forced), else first non-forced, else off. Forced tracks
    /// are only auto-picked when they match the preferred language
    /// and nothing else does.
    pub fn auto(tracks: &[SubtitleTrack], preferred_lang: &str) -> Self {
        let pref = preferred_lang.to_ascii_lowercase();
        let matches_pref = |t: &SubtitleTrack| {
            !pref.is_empty()
                && t.language
                    .split('-')
                    .next()
                    .map(|p| p.eq_ignore_ascii_case(&pref))
                    .unwrap_or(false)
        };
        let pick = tracks
            .iter()
            .position(|t| !t.forced && matches_pref(t))
            .or_else(|| tracks.iter().position(|t| !t.forced))
            .or_else(|| tracks.iter().position(|t| matches_pref(t)));
        Self { active: pick }
    }

    /// Cycle Off -> track 0 -> track 1 -> ... -> Off.
    pub fn cycle(&mut self, track_count: usize) {
        self.active = match self.active {
            None if track_count > 0 => Some(0),
            Some(i) if i + 1 < track_count => Some(i + 1),
            _ => None,
        };
    }

    pub fn label(&self, tracks: &[SubtitleTrack]) -> String {
        match self.active.and_then(|i| tracks.get(i)) {
            Some(t) => t.label.clone(),
            None => "Subtitles off".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_language_and_flags() {
        let en = SubtitleTrack::sidecar(PathBuf::from("/v/movie.en.forced.srt")).unwrap();
        assert_eq!(en.language, "en");
        assert!(en.forced);
        assert_eq!(en.label, "English (SRT)");
        let pt = SubtitleTrack::sidecar(PathBuf::from("/v/movie.pt-BR.vtt")).unwrap();
        assert_eq!(pt.language, "pt-BR");
        assert_eq!(pt.format, SubtitleFormat::WebVtt);
        let plain = SubtitleTrack::sidecar(PathBuf::from("/v/movie.srt")).unwrap();
        assert_eq!(plain.language, "");
        assert_eq!(plain.label, "Subtitles (SRT)");
        assert!(SubtitleTrack::sidecar(PathBuf::from("/v/movie.mp4")).is_none());
    }

    #[test]
    fn srt_and_vtt_cues_parse_and_lookup() {
        let srt = "1\n00:00:01,000 --> 00:00:03,500\n<i>Hello</i> there\n\n\
                   2\n00:00:04,000 --> 00:00:06,000\nSecond line\n";
        let sheet = CueSheet::parse(SubtitleFormat::Srt, srt);
        assert_eq!(sheet.cues.len(), 2);
        assert_eq!(sheet.cue_at(2.0).unwrap().text, "Hello there");
        assert!(sheet.cue_at(3.5).is_none());
        assert_eq!(sheet.cue_at(5.0).unwrap().text, "Second line");

        let vtt = "WEBVTT\n\n00:01.000 --> 00:03.000 align:start\nHi\n";
        let sheet = CueSheet::parse(SubtitleFormat::WebVtt, vtt);
        assert_eq!(sheet.cues.len(), 1);
        assert_eq!(sheet.cue_at(1.5).unwrap().text, "Hi");
    }

    #[test]
    fn auto_selection_prefers_language_then_first_non_forced() {
        let tracks = vec![
            SubtitleTrack::sidecar(PathBuf::from("/v/m.es.srt")).unwrap(),
            SubtitleTrack::sidecar(PathBuf::from("/v/m.en.forced.srt")).unwrap(),
            SubtitleTrack::sidecar(PathBuf::from("/v/m.en.srt")).unwrap(),
        ];
        assert_eq!(SubtitleSelection::auto(&tracks, "en").active, Some(2));
        assert_eq!(SubtitleSelection::auto(&tracks, "fr").active, Some(0));
        assert_eq!(SubtitleSelection::auto(&[], "en").active, None);
        let mut sel = SubtitleSelection::off();
        sel.cycle(2);
        assert_eq!(sel.active, Some(0));
        sel.cycle(2);
        assert_eq!(sel.active, Some(1));
        sel.cycle(2);
        assert_eq!(sel.active, None);
    }
}
