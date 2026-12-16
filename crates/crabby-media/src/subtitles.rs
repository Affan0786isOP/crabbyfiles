//! Subtitle track model: sidecar discovery, SRT/WebVTT/ASS cue
//! parsing, and track selection. Embedded Matroska/WebM
//! subtitle tracks are listed from the container probe
//! ([`crate::matroska`]) with language/forced/HI flags, but
//! their cues are not extracted from clusters yet, so an
//! embedded track has no cue sheet; only sidecar files are
//! parsed into cues today. Embedded MP4 subtitle listing is
//! not implemented yet.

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

/// Embedded subtitle tracks declared by a Matroska/WebM
/// container probe, in track order. Listing only: cue
/// extraction from clusters is not implemented yet, so these
/// tracks have `path: None` and yield no cue sheet.
pub fn embedded_from_matroska(info: &crate::matroska::MatroskaInfo) -> Vec<SubtitleTrack> {
    info.subtitle_tracks()
        .map(|track| {
            let language = track
                .language_bcp47
                .clone()
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| track.language.clone());
            let base = match track.name.as_deref().filter(|n| !n.is_empty()) {
                Some(name) => name.to_string(),
                None if !language.is_empty() => language_name(&language),
                None => "Subtitles".to_string(),
            };
            SubtitleTrack {
                language,
                label: format!("{base} (embedded, {})", track.codec_label()),
                format: SubtitleFormat::Embedded,
                path: None,
                forced: track.forced,
                hearing_impaired: track.hearing_impaired,
            }
        })
        .collect()
}

/// Discover embedded Matroska/WebM subtitle tracks for a media
/// file by probing its head window (metadata sits before the
/// first Cluster). Non-EBML files yield an empty list.
pub fn discover_embedded(media_path: &Path) -> Vec<SubtitleTrack> {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(media_path) else {
        return Vec::new();
    };
    let mut head = vec![0u8; 4 * 1024 * 1024];
    let Ok(n) = file.read(&mut head) else {
        return Vec::new();
    };
    head.truncate(n);
    if !crate::matroska::looks_like_ebml(&head) {
        return Vec::new();
    }
    match crate::matroska::parse_matroska(&head) {
        Ok(info) => embedded_from_matroska(&info),
        Err(_) => Vec::new(),
    }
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
            SubtitleFormat::Ass => parse_ass(text),
            // Embedded streams are represented, not extracted yet.
            SubtitleFormat::Embedded => Vec::new(),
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

/// ASS/SSA `[Events]` parsing: the `Format:` line declares the
/// field order (Text is last and may contain commas), Dialogue
/// lines become cues, Comment lines are skipped, override tags
/// `{...}` are stripped, `\N`/`\n` become line breaks and
/// `\h` a space. Styling/positioning is not rendered.
fn parse_ass(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut in_events = false;
    // Default SSA field order when no Format line precedes.
    let mut fields: Vec<String> = [
        "layer", "start", "end", "style", "name", "marginl", "marginr", "marginv", "effect", "text",
    ]
    .iter()
    .map(|f| f.to_string())
    .collect();
    for raw_line in text.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.starts_with('[') {
            in_events = line.eq_ignore_ascii_case("[events]");
            continue;
        }
        if !in_events {
            continue;
        }
        if let Some(rest) = strip_prefix_ci(line, "format:") {
            fields = rest
                .split(',')
                .map(|f| f.trim().to_ascii_lowercase())
                .collect();
            continue;
        }
        let Some(rest) = strip_prefix_ci(line, "dialogue:") else {
            continue;
        };
        // Split into at most fields.len() parts; Text (wherever
        // the Format puts it, conventionally last) keeps commas.
        let text_idx = fields
            .iter()
            .position(|f| f == "text")
            .unwrap_or(fields.len() - 1);
        let mut parts: Vec<&str> = Vec::new();
        let mut rest = rest.trim_start();
        for i in 0..fields.len() {
            if i == text_idx {
                parts.push(rest);
                break;
            }
            match rest.split_once(',') {
                Some((head, tail)) => {
                    parts.push(head.trim());
                    rest = tail;
                }
                None => {
                    parts.push(rest.trim());
                    break;
                }
            }
        }
        let get = |name: &str| -> Option<&str> {
            fields
                .iter()
                .position(|f| f == name)
                .and_then(|i| parts.get(i).copied())
        };
        let (Some(start), Some(end), Some(text)) = (get("start"), get("end"), get("text")) else {
            continue;
        };
        let (Some(start_secs), Some(end_secs)) =
            (parse_ass_timestamp(start), parse_ass_timestamp(end))
        else {
            continue;
        };
        let text = clean_ass_text(text);
        if text.is_empty() || end_secs <= start_secs {
            continue;
        }
        cues.push(Cue {
            start_secs,
            end_secs,
            text,
        });
    }
    cues
}

fn strip_prefix_ci<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    if line.len() >= prefix.len() && line[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&line[prefix.len()..])
    } else {
        None
    }
}

/// ASS timestamps are `H:MM:SS.cc` (centiseconds).
fn parse_ass_timestamp(s: &str) -> Option<f64> {
    parse_timestamp(s.trim())
}

fn clean_ass_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                // Override block: skip to closing brace.
                for c in chars.by_ref() {
                    if c == '}' {
                        break;
                    }
                }
            }
            '\\' => match chars.next() {
                Some('N') | Some('n') => out.push('\n'),
                Some('h') => out.push(' '),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            },
            _ => out.push(ch),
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
    fn ass_dialogue_parses_with_format_and_overrides() {
        let ass = "[Script Info]\nTitle: Demo\n\n[Events]\n\
                   Format: Layer, Start, End, Style, Text\n\
                   Dialogue: 0,0:00:01.00,0:00:03.50,Default,{\\an8}Hello,\\Nworld\\h!\n\
                   Comment: 0,0:00:04.00,0:00:05.00,Default,not a cue\n\
                   Dialogue: 0,0:00:06.25,0:00:08.00,Default,Second {\\i1}line{\\i0}\n";
        let sheet = CueSheet::parse(SubtitleFormat::Ass, ass);
        assert_eq!(sheet.cues.len(), 2, "{:?}", sheet.cues);
        assert_eq!(sheet.cue_at(2.0).unwrap().text, "Hello,\nworld !");
        assert_eq!(sheet.cue_at(7.0).unwrap().text, "Second line");
        assert!(sheet.cue_at(4.5).is_none());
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
    #[test]
    fn embedded_matroska_subtitles_are_listed_not_extracted() {
        let info =
            crate::matroska::parse_matroska(&crate::matroska::test_fixtures::sample_mkv()).unwrap();
        let tracks = embedded_from_matroska(&info);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].language, "eng");
        assert!(tracks[0].forced);
        assert_eq!(tracks[0].format, SubtitleFormat::Embedded);
        assert!(tracks[0].path.is_none());
        assert!(
            tracks[0].label.contains("English forced"),
            "{}",
            tracks[0].label
        );
        assert!(tracks[0].label.contains("embedded"), "{}", tracks[0].label);
        assert_eq!(tracks[1].language, "ja");
        assert!(tracks[1].hearing_impaired);
        // Listed, but no cue extraction yet.
        assert!(CueSheet::load(&tracks[0]).is_none());

        // discover_embedded reads the container head from disk.
        let dir =
            std::env::temp_dir().join(format!("crabby-media-embedded-subs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let movie = dir.join("harbor.mkv");
        std::fs::write(&movie, crate::matroska::test_fixtures::sample_mkv()).unwrap();
        assert_eq!(discover_embedded(&movie).len(), 2);
        let not_mkv = dir.join("song.mp3");
        std::fs::write(&not_mkv, b"ID3 not matroska").unwrap();
        assert!(discover_embedded(&not_mkv).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
