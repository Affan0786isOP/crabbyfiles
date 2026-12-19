//! Playlist interchange: M3U / M3U8, PLS and XSPF import + export.
//!
//! Playlists created in other players (VLC, foobar2000, Winamp,
//! MusicBee, ...) arrive as `.m3u`/`.m3u8`/`.pls` text files;
//! playlists made here should leave the same way. This module is
//! the whole surface: parse (bounded, hostile-input safe),
//! resolve entries against a scanned [`Library`], and serialize
//! a [`Playlist`] back out, absolute or relative to a base
//! directory so a playlist folder stays portable.
//!
//! Honest scope:
//! - Local paths and `file://` URLs resolve to library tracks.
//!   Remote entries (`http://`, `https://`, other schemes) are
//!   preserved in the parsed model and named in the resolution
//!   report, never fetched (no network in the player) and never
//!   silently dropped.
//! - `#EXTINF` duration/title and PLS `TitleN`/`LengthN` are
//!   carried as metadata hints; they never override real tags
//!   from the file itself.
//! - Export writes real paths from the library; dangling track
//!   ids are skipped and counted, not written as fake entries.

use std::path::{Component, Path, PathBuf};

use crate::library::Library;
use crate::playlist::Playlist;

/// Hard caps: a playlist is a text list, not a database dump.
pub const MAX_PLAYLIST_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_PLAYLIST_ENTRIES: usize = 50_000;
pub const MAX_ENTRY_CHARS: usize = 4_096;
/// Title hints are display text, capped like PLS titles.
pub const MAX_TITLE_CHARS: usize = 512;

/// First `MAX_PLAYLIST_BYTES` of `text`, backed off to a char
/// boundary (slicing at the raw cap panics when a multibyte
/// char straddles it). Returns (slice, was_truncated).
fn capped_text(text: &str) -> (&str, bool) {
    if text.len() <= MAX_PLAYLIST_BYTES {
        return (text, false);
    }
    let mut end = MAX_PLAYLIST_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

fn cap_title(title: &str) -> String {
    title.chars().take(MAX_TITLE_CHARS).collect()
}

/// Duration hints past a week are forged metadata, not a
/// track length; drop them instead of displaying them.
pub const MAX_DURATION_HINT_SECS: f64 = 7.0 * 24.0 * 3600.0;

fn plausible_duration(secs: f64) -> Option<f64> {
    (secs.is_finite() && (0.0..=MAX_DURATION_HINT_SECS).contains(&secs)).then_some(secs)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaylistFormat {
    M3u,
    Pls,
    Xspf,
}

impl PlaylistFormat {
    /// Sniff by extension, then by content (`[playlist]` header
    /// or `#EXTM3U`). `None` = not a playlist we claim.
    pub fn detect(path: &Path, text: &str) -> Option<PlaylistFormat> {
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            match ext.to_ascii_lowercase().as_str() {
                "m3u" | "m3u8" => return Some(PlaylistFormat::M3u),
                "pls" => return Some(PlaylistFormat::Pls),
                "xspf" => return Some(PlaylistFormat::Xspf),
                _ => {}
            }
        }
        // Sniff only a bounded head: lowercasing/scanning a
        // whole hostile text here is unbounded work.
        let trimmed = text.trim_start_matches('\u{feff}').trim_start();
        let mut head_end = trimmed.len().min(4096);
        while !trimmed.is_char_boundary(head_end) {
            head_end -= 1;
        }
        let head = &trimmed[..head_end];
        let lower = head.to_ascii_lowercase();
        if head.starts_with("#EXTM3U") {
            Some(PlaylistFormat::M3u)
        } else if lower.starts_with("[playlist]") {
            Some(PlaylistFormat::Pls)
        } else if lower.contains("<playlist") && lower.contains("xspf.org") {
            Some(PlaylistFormat::Xspf)
        } else {
            None
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            PlaylistFormat::M3u => "m3u8",
            PlaylistFormat::Pls => "pls",
            PlaylistFormat::Xspf => "xspf",
        }
    }
}

/// One parsed entry, before library resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaylistEntry {
    /// Raw location text as written (path or URL).
    pub location: String,
    /// `#EXTINF` / PLS title hint, if present.
    pub title: Option<String>,
    /// Duration hint in seconds (`-1`/absent = unknown).
    pub duration_secs: Option<f64>,
}

impl PlaylistEntry {
    pub fn is_remote(&self) -> bool {
        remote_scheme(&self.location).is_some()
    }
    /// Local filesystem path this entry names, resolved against
    /// `base_dir` (the playlist file's folder) when relative.
    /// `None` for remote entries. `file://` URLs are decoded
    /// (percent-escapes, `localhost`, Windows drive form).
    pub fn local_path(&self, base_dir: &Path) -> Option<PathBuf> {
        let loc = self.location.trim();
        if let Some(scheme) = scheme_of(loc) {
            if scheme.eq_ignore_ascii_case("file") {
                let path = file_url_to_path(&loc[scheme.len() + 1..])?;
                return if path.is_absolute() || has_windows_drive(&path.to_string_lossy()) {
                    Some(path)
                } else {
                    Some(normalize_path(&base_dir.join(path)))
                };
            }
            return None;
        }
        if loc.chars().any(|c| matches!(c, '\0' | '\n' | '\r')) {
            return None;
        }
        let p = PathBuf::from(loc.replace('\\', "/"));
        if p.is_absolute() || has_windows_drive(loc) {
            Some(p)
        } else {
            Some(normalize_path(&base_dir.join(p)))
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedPlaylist {
    pub format: Option<PlaylistFormat>,
    /// `#PLAYLIST:` name (M3U) when present.
    pub name: Option<String>,
    pub entries: Vec<PlaylistEntry>,
    /// Lines skipped as malformed/overlong, named by count only.
    pub skipped_lines: usize,
    /// True when a cap stopped parsing (entries may be partial).
    pub truncated: bool,
}

/// URI scheme of `loc` (`http`, `file`, ...), with or
/// without the `//` authority marker: `http:example/x` is
/// still a remote URL, never a local file whose name starts
/// `http:`. A scheme starts with a letter (`123://x` is a
/// path), and a single letter is a Windows drive (`C:/x`).
fn scheme_of(loc: &str) -> Option<&str> {
    let (scheme, _) = loc.split_once(':')?;
    if scheme.len() > 1
        && scheme.len() <= 32
        && scheme
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        Some(scheme)
    } else {
        None
    }
}

fn remote_scheme(loc: &str) -> Option<&str> {
    scheme_of(loc.trim()).filter(|s| !s.eq_ignore_ascii_case("file"))
}

fn has_windows_drive(loc: &str) -> bool {
    let b = loc.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\')
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn file_url_to_path(rest: &str) -> Option<PathBuf> {
    // file:///abs/path, file://localhost/abs, file:///C:/path,
    // file://host/share (UNC-ish: kept as //host/share),
    // file:/abs, file:relative. `localhost` only counts as
    // the whole authority: file://localhost.evil/share is a
    // remote host, and stripping the prefix would leave a
    // relative ".evil/..." path resolved against the
    // playlist folder.
    let path = if let Some(authority) = rest.strip_prefix("//") {
        if authority == "localhost" || authority.is_empty() {
            return None;
        } else if let Some(p) = authority.strip_prefix("localhost/") {
            format!("/{p}")
        } else if authority.starts_with('/') {
            authority.to_string()
        } else {
            format!("//{authority}")
        }
    } else {
        rest.to_string()
    };
    let decoded = percent_decode(&path);
    if decoded.is_empty() || decoded.chars().any(|c| matches!(c, '\0' | '\n' | '\r')) {
        return None;
    }
    if has_windows_drive(decoded.trim_start_matches('/')) {
        return Some(PathBuf::from(decoded.trim_start_matches('/')));
    }
    Some(PathBuf::from(decoded))
}

/// Lexical `.`/`..` normalization (no filesystem access, no
/// symlink resolution): `a/b/../c` -> `a/c`. Leading `..` on a
/// relative path is preserved.
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if out.file_name().is_some() {
                    out.pop();
                } else if !out.has_root() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Parse M3U/M3U8 text. Accepts plain path lists (no `#EXTM3U`),
/// `#EXTINF:<secs>,<title>`, `#PLAYLIST:<name>`, CRLF, BOM.
pub fn parse_m3u(text: &str) -> ParsedPlaylist {
    let mut out = ParsedPlaylist {
        format: Some(PlaylistFormat::M3u),
        ..Default::default()
    };
    let (text, truncated) = capped_text(text);
    out.truncated = truncated;
    let mut pending: Option<(Option<f64>, Option<String>)> = None;
    for (line_no, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        if line_no >= MAX_PLAYLIST_ENTRIES * 4 {
            out.truncated = true;
            break;
        }
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            if let Some(ext) = rest.strip_prefix("EXTINF:") {
                let (dur, title) = match ext.split_once(',') {
                    Some((d, t)) => (d.trim(), Some(cap_title(t.trim()))),
                    None => (ext.trim(), None),
                };
                // EXTINF may carry attributes: `123 tvg-id="x",Title`.
                let secs = dur
                    .split_whitespace()
                    .next()
                    .and_then(|d| d.parse::<f64>().ok())
                    .and_then(plausible_duration);
                pending = Some((secs, title.filter(|t| !t.is_empty())));
            } else if let Some(name) = rest.strip_prefix("PLAYLIST:") {
                let name = name.trim();
                if !name.is_empty() && name.chars().count() <= 256 {
                    out.name = Some(name.to_string());
                }
            }
            continue;
        }
        if line.chars().count() > MAX_ENTRY_CHARS
            || line.chars().any(|c| matches!(c, '\0' | '\n' | '\r'))
        {
            out.skipped_lines += 1;
            pending = None;
            continue;
        }
        if out.entries.len() >= MAX_PLAYLIST_ENTRIES {
            out.truncated = true;
            break;
        }
        let (duration_secs, title) = pending.take().unwrap_or((None, None));
        out.entries.push(PlaylistEntry {
            location: line.to_string(),
            title,
            duration_secs,
        });
    }
    out
}

/// Parse PLS (INI-shaped `[playlist]`, `FileN`/`TitleN`/`LengthN`,
/// `NumberOfEntries`). Entries are ordered by N, gaps tolerated.
pub fn parse_pls(text: &str) -> ParsedPlaylist {
    let mut out = ParsedPlaylist {
        format: Some(PlaylistFormat::Pls),
        ..Default::default()
    };
    let (text, truncated) = capped_text(text);
    out.truncated = truncated;
    let mut files: std::collections::BTreeMap<u32, PlaylistEntry> = Default::default();
    for (line_no, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        if line_no >= MAX_PLAYLIST_ENTRIES * 4 {
            out.truncated = true;
            break;
        }
        let line = raw.trim();
        if line.is_empty() || line.starts_with('[') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            out.skipped_lines += 1;
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        let split = key.find(|c: char| c.is_ascii_digit());
        let Some(at) = split else { continue };
        let (kind, num) = key.split_at(at);
        let Ok(n) = num.parse::<u32>() else { continue };
        if n == 0 || n as usize > MAX_PLAYLIST_ENTRIES {
            out.skipped_lines += 1;
            continue;
        }
        let entry = files.entry(n).or_insert_with(|| PlaylistEntry {
            location: String::new(),
            title: None,
            duration_secs: None,
        });
        match kind {
            "file" => {
                if value.chars().count() <= MAX_ENTRY_CHARS
                    && !value.chars().any(|c| matches!(c, '\0' | '\n' | '\r'))
                {
                    entry.location = value.to_string();
                } else {
                    out.skipped_lines += 1;
                }
            }
            "title" => {
                if !value.is_empty() {
                    entry.title = Some(cap_title(value));
                }
            }
            "length" => {
                entry.duration_secs = value.parse::<f64>().ok().and_then(plausible_duration);
            }
            _ => {}
        }
    }
    out.entries = files
        .into_values()
        .filter(|e| !e.location.is_empty())
        .collect();
    out
}

pub fn parse_playlist(text: &str, format: PlaylistFormat) -> ParsedPlaylist {
    match format {
        PlaylistFormat::M3u => parse_m3u(text),
        PlaylistFormat::Pls => parse_pls(text),
        PlaylistFormat::Xspf => parse_xspf(text),
    }
}

/// Outcome of resolving parsed entries against the library.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportReport {
    /// Library track ids in playlist order (dupes kept: a
    /// playlist may legitimately repeat a track).
    pub track_ids: Vec<u64>,
    /// Local paths with no matching library track (not scanned,
    /// moved, or deleted) — named so the UI can offer a rescan.
    pub missing_paths: Vec<PathBuf>,
    /// Remote locations, preserved by name, never fetched.
    pub remote_locations: Vec<String>,
    /// The parse hit a cap: entries are a prefix, not the
    /// complete playlist (carried from the parsed model so
    /// summaries cannot present a partial import as whole).
    pub truncated: bool,
    /// Malformed/overlong lines skipped while parsing.
    pub skipped_lines: usize,
}

impl ImportReport {
    pub fn summary(&self) -> String {
        let mut out = format!(
            "{} tracks matched, {} missing, {} remote (not fetched)",
            self.track_ids.len(),
            self.missing_paths.len(),
            self.remote_locations.len()
        );
        if self.skipped_lines > 0 {
            out.push_str(&format!(
                "; {} malformed/overlong line(s) skipped",
                self.skipped_lines
            ));
        }
        if self.truncated {
            out.push_str("; playlist truncated at cap (incomplete)");
        }
        out
    }
}

/// Resolve entries to library tracks by normalized path.
/// Matching is exact-path after lexical normalization; on
/// case-insensitive filesystems the caller scans the same
/// paths, so no fuzzy title matching is faked here.
pub fn resolve_import(parsed: &ParsedPlaylist, base_dir: &Path, library: &Library) -> ImportReport {
    let mut by_path: std::collections::HashMap<PathBuf, u64> = Default::default();
    for track in library.tracks() {
        by_path.insert(normalize_path(&track.path), track.id);
    }
    let mut report = ImportReport {
        truncated: parsed.truncated,
        skipped_lines: parsed.skipped_lines,
        ..Default::default()
    };
    for entry in &parsed.entries {
        match entry.local_path(base_dir) {
            None => report.remote_locations.push(entry.location.clone()),
            Some(path) => match by_path.get(&normalize_path(&path)) {
                Some(id) => report.track_ids.push(*id),
                None => report.missing_paths.push(path),
            },
        }
    }
    report
}

/// Build a named [`Playlist`] from a resolution report.
pub fn playlist_from_import(
    name: &str,
    parsed: &ParsedPlaylist,
    report: &ImportReport,
) -> Playlist {
    let mut playlist = Playlist::new(
        parsed
            .name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| name.to_string()),
    );
    playlist.track_ids = report.track_ids.clone();
    playlist
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportReport {
    pub text: String,
    pub written: usize,
    /// Dangling ids skipped (track removed from library).
    pub skipped_dangling: usize,
}

/// Path of `target` relative to `base_dir` when both are
/// absolute and share a prefix walk; otherwise the target as-is.
pub fn relative_path(target: &Path, base_dir: &Path) -> PathBuf {
    let target = normalize_path(target);
    let base = normalize_path(base_dir);
    if !target.is_absolute() || !base.is_absolute() {
        return target;
    }
    let t: Vec<_> = target.components().collect();
    let b: Vec<_> = base.components().collect();
    let mut common = 0;
    while common < t.len() && common < b.len() && t[common] == b[common] {
        common += 1;
    }
    if common == 0 {
        return target;
    }
    let mut out = PathBuf::new();
    for _ in common..b.len() {
        out.push("..");
    }
    for comp in &t[common..] {
        out.push(comp.as_os_str());
    }
    if out.as_os_str().is_empty() {
        target
    } else {
        out
    }
}

fn display_title(artist: &str, title: &str) -> String {
    match (artist.trim(), title.trim()) {
        ("", t) => t.to_string(),
        (a, "") => a.to_string(),
        (a, t) => format!("{a} - {t}"),
    }
}

/// Serialize as extended M3U8 (UTF-8). `relative_to` makes paths
/// portable with the playlist folder; `None` writes absolutes.
pub fn export_m3u(
    playlist: &Playlist,
    library: &Library,
    relative_to: Option<&Path>,
) -> ExportReport {
    let mut report = ExportReport::default();
    let mut text = String::from("#EXTM3U\n");
    if !playlist.name.trim().is_empty() {
        text.push_str(&format!("#PLAYLIST:{}\n", sanitize_line(&playlist.name)));
    }
    for id in &playlist.track_ids {
        let Some(track) = library.get(*id) else {
            report.skipped_dangling += 1;
            continue;
        };
        let secs = track
            .duration_secs
            .filter(|d| d.is_finite() && *d >= 0.0)
            .map(|d| d.round() as i64)
            .unwrap_or(-1);
        text.push_str(&format!(
            "#EXTINF:{secs},{}\n",
            sanitize_line(&display_title(&track.artist, &track.title))
        ));
        let path = match relative_to {
            Some(base) => relative_path(&track.path, base),
            None => track.path.clone(),
        };
        // A path is one playlist line: a newline in a hostile
        // filename must not forge extra entries on re-import,
        // and a leading '#' would re-import as a comment.
        let mut line = sanitize_line(&path.display().to_string());
        if line.starts_with('#') {
            line = format!("./{line}");
        }
        text.push_str(&format!("{line}\n"));
        report.written += 1;
    }
    report.text = text;
    report
}

/// Serialize as PLS v2.
pub fn export_pls(
    playlist: &Playlist,
    library: &Library,
    relative_to: Option<&Path>,
) -> ExportReport {
    let mut report = ExportReport::default();
    let mut body = String::new();
    let mut n = 0usize;
    for id in &playlist.track_ids {
        let Some(track) = library.get(*id) else {
            report.skipped_dangling += 1;
            continue;
        };
        n += 1;
        let path = match relative_to {
            Some(base) => relative_path(&track.path, base),
            None => track.path.clone(),
        };
        let secs = track
            .duration_secs
            .filter(|d| d.is_finite() && *d >= 0.0)
            .map(|d| d.round() as i64)
            .unwrap_or(-1);
        body.push_str(&format!(
            "File{n}={}\nTitle{n}={}\nLength{n}={secs}\n",
            sanitize_line(&path.display().to_string()),
            sanitize_line(&display_title(&track.artist, &track.title))
        ));
        report.written += 1;
    }
    report.text = format!("[playlist]\n{body}NumberOfEntries={n}\nVersion=2\n");
    report
}

/// XML entity decoding for XSPF text nodes (named + numeric).
fn xml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        let tail = &rest[idx..];
        let Some(end) = tail.find(';').filter(|&e| e <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let ent = &tail[1..end];
        let decoded = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => ent
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// Text of the first `<tag>...</tag>` inside `block`
/// (namespace prefix on the tag tolerated), entity-decoded.
fn xml_tag_text(block: &str, tag: &str) -> Option<String> {
    let lower = block.to_ascii_lowercase();
    let mut search = 0usize;
    loop {
        let open = lower[search..].find('<')? + search;
        let close_angle = lower[open..].find('>')? + open;
        let raw = lower[open + 1..close_angle].trim();
        let name = raw.rsplit(':').next().unwrap_or(raw);
        let name = name.split_whitespace().next().unwrap_or(name);
        if name == tag && !raw.starts_with('/') {
            if raw.ends_with('/') {
                return Some(String::new());
            }
            let end_tag = format!("</{tag}>");
            // Closing tag may carry the same prefix; search the
            // bare name after `</`.
            let mut scan = close_angle + 1;
            loop {
                let c = lower[scan..].find("</")? + scan;
                let gt = lower[c..].find('>')? + c;
                let cname = lower[c + 2..gt].trim();
                if cname.rsplit(':').next().unwrap_or(cname) == tag {
                    return Some(xml_unescape(block[close_angle + 1..c].trim()));
                }
                scan = gt + 1;
                let _ = &end_tag;
            }
        }
        search = close_angle + 1;
    }
}

/// Parse XSPF (XML Shareable Playlist Format): `<playlist>`
/// title plus `<trackList><track>` location/title/creator/
/// duration (milliseconds in the spec). Bounded like the
/// other parsers; a track without a location is skipped and
/// counted, remote locations are preserved, never fetched.
pub fn parse_xspf(text: &str) -> ParsedPlaylist {
    let mut parsed = ParsedPlaylist {
        format: Some(PlaylistFormat::Xspf),
        ..Default::default()
    };
    let (text, truncated) = capped_text(text);
    parsed.truncated = truncated;
    // Playlist title is the first <title> before <trackList>.
    let lower = text.to_ascii_lowercase();
    let head_end = lower.find("<tracklist").unwrap_or(text.len());
    parsed.name = xml_tag_text(&text[..head_end], "title")
        .filter(|t| !t.trim().is_empty())
        .map(|t| cap_title(t.trim()));
    let mut scan = 0usize;
    while let Some(rel) = lower[scan..].find("<track") {
        let start = scan + rel;
        // `<trackList>` itself is not a track.
        let after = &lower[start + 6..];
        if after.starts_with("list") {
            scan = start + 6;
            continue;
        }
        let Some(end_rel) = lower[start..].find("</track>") else {
            parsed.skipped_lines += 1;
            break;
        };
        let block = &text[start..start + end_rel];
        scan = start + end_rel + 8;
        if parsed.entries.len() >= MAX_PLAYLIST_ENTRIES {
            parsed.truncated = true;
            break;
        }
        let Some(location) = xml_tag_text(block, "location")
            // file:// URIs are percent-decoded by local_path;
            // relative/remote URIs decode here exactly once.
            .map(|l| {
                let l = l.trim();
                if l.to_ascii_lowercase().starts_with("file://") {
                    l.to_string()
                } else {
                    percent_decode(l)
                }
            })
            .filter(|l| {
                !l.is_empty()
                    && l.chars().count() <= MAX_ENTRY_CHARS
                    && !l.chars().any(|c| matches!(c, '\0' | '\n' | '\r'))
            })
        else {
            parsed.skipped_lines += 1;
            continue;
        };
        let title = match (xml_tag_text(block, "creator"), xml_tag_text(block, "title")) {
            (Some(a), Some(t)) if !a.trim().is_empty() && !t.trim().is_empty() => {
                Some(cap_title(&format!("{} - {}", a.trim(), t.trim())))
            }
            (_, Some(t)) if !t.trim().is_empty() => Some(cap_title(t.trim())),
            _ => None,
        };
        let duration_secs = xml_tag_text(block, "duration")
            .and_then(|d| d.trim().parse::<f64>().ok())
            .map(|ms| ms / 1000.0)
            .and_then(plausible_duration);
        parsed.entries.push(PlaylistEntry {
            location,
            title,
            duration_secs,
        });
    }
    parsed
}

fn percent_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        let c = b as char;
        if c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | '~' | ':') {
            out.push(c);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Serialize as XSPF 1.0. Locations are URIs: absolute paths
/// become `file://` URIs, relative (portable) paths stay
/// relative, both percent-encoded; duration is milliseconds.
pub fn export_xspf(
    playlist: &Playlist,
    library: &Library,
    relative_to: Option<&Path>,
) -> ExportReport {
    let mut report = ExportReport::default();
    let mut body = String::new();
    for id in &playlist.track_ids {
        let Some(track) = library.get(*id) else {
            report.skipped_dangling += 1;
            continue;
        };
        let path = match relative_to {
            Some(base) => relative_path(&track.path, base),
            None => track.path.clone(),
        };
        let raw = path.display().to_string().replace('\\', "/");
        let location = if path.is_absolute() {
            format!("file://{}", percent_encode_path(&raw))
        } else {
            percent_encode_path(&raw)
        };
        body.push_str("    <track>\n");
        body.push_str(&format!(
            "      <location>{}</location>\n",
            xml_escape(&location)
        ));
        if !track.title.trim().is_empty() {
            body.push_str(&format!(
                "      <title>{}</title>\n",
                xml_escape(track.title.trim())
            ));
        }
        if !track.artist.trim().is_empty() {
            body.push_str(&format!(
                "      <creator>{}</creator>\n",
                xml_escape(track.artist.trim())
            ));
        }
        if let Some(secs) = track.duration_secs.filter(|d| d.is_finite() && *d >= 0.0) {
            body.push_str(&format!(
                "      <duration>{}</duration>\n",
                (secs * 1000.0).round() as i64
            ));
        }
        body.push_str("    </track>\n");
        report.written += 1;
    }
    let title = if playlist.name.trim().is_empty() {
        String::new()
    } else {
        format!("  <title>{}</title>\n", xml_escape(playlist.name.trim()))
    };
    report.text = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<playlist version=\"1\" xmlns=\"http://xspf.org/ns/0/\">\n{title}  <trackList>\n{body}  </trackList>\n</playlist>\n"
    );
    report
}

fn sanitize_line(s: &str) -> String {
    s.chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\0') {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::Track;

    fn library_with(paths: &[&str]) -> (Library, Vec<u64>) {
        let mut lib = Library::new();
        let mut ids = Vec::new();
        for p in paths {
            let mut t = Track::from_path(0, PathBuf::from(p), 1).unwrap();
            t.artist = "Artist".into();
            t.duration_secs = Some(61.4);
            ids.push(lib.insert(t));
        }
        (lib, ids)
    }

    #[test]
    fn m3u_parse_extinf_relative_remote_and_file_url() {
        let text = "\u{feff}#EXTM3U\r\n#PLAYLIST:Road Mix\r\n#EXTINF:123,Artist - Song\r\nsub/song one.mp3\r\n#EXTINF:-1,Stream\r\nhttps://example.invalid/live.mp3\r\nfile:///music/two%20words.flac\r\n../up.mp3\n";
        let parsed = parse_m3u(text);
        assert_eq!(parsed.name.as_deref(), Some("Road Mix"));
        assert_eq!(parsed.entries.len(), 4);
        assert_eq!(parsed.entries[0].duration_secs, Some(123.0));
        assert_eq!(parsed.entries[0].title.as_deref(), Some("Artist - Song"));
        assert_eq!(
            parsed.entries[0].local_path(Path::new("/music/lists")),
            Some(PathBuf::from("/music/lists/sub/song one.mp3"))
        );
        assert!(parsed.entries[1].is_remote());
        assert_eq!(
            parsed.entries[2].local_path(Path::new("/x")),
            Some(PathBuf::from("/music/two words.flac"))
        );
        assert_eq!(
            parsed.entries[3].local_path(Path::new("/music/lists")),
            Some(PathBuf::from("/music/up.mp3"))
        );
    }

    #[test]
    fn pls_parse_orders_by_index_and_tolerates_gaps() {
        let text = "[playlist]\nFile2=b.mp3\nTitle2=Bee\nLength2=42\nFile1=a.mp3\nNumberOfEntries=2\nVersion=2\n";
        let parsed = parse_pls(text);
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.entries[0].location, "a.mp3");
        assert_eq!(parsed.entries[1].title.as_deref(), Some("Bee"));
        assert_eq!(parsed.entries[1].duration_secs, Some(42.0));
    }

    #[test]
    fn import_resolves_matches_missing_and_remote() {
        let (lib, ids) = library_with(&["/music/a.mp3", "/music/b.flac"]);
        let parsed =
            parse_m3u("#EXTM3U\na.mp3\nmissing.mp3\nhttps://x.invalid/s.mp3\nb.flac\na.mp3\n");
        let report = resolve_import(&parsed, Path::new("/music"), &lib);
        assert_eq!(report.track_ids, vec![ids[0], ids[1], ids[0]]);
        assert_eq!(
            report.missing_paths,
            vec![PathBuf::from("/music/missing.mp3")]
        );
        assert_eq!(report.remote_locations.len(), 1);
        assert!(report.summary().contains("3 tracks matched"));
    }

    #[test]
    fn export_round_trips_m3u_and_pls_relative() {
        let (lib, ids) = library_with(&["/music/rock/a.mp3", "/music/pop/b.flac"]);
        let mut playlist = Playlist::new("Mix");
        playlist.track_ids = vec![ids[0], 9999, ids[1]];
        let m3u = export_m3u(&playlist, &lib, Some(Path::new("/music/lists")));
        assert_eq!((m3u.written, m3u.skipped_dangling), (2, 1));
        assert!(m3u.text.contains("../rock/a.mp3"));
        let parsed = parse_m3u(&m3u.text);
        assert_eq!(parsed.name.as_deref(), Some("Mix"));
        let report = resolve_import(&parsed, Path::new("/music/lists"), &lib);
        assert_eq!(report.track_ids, vec![ids[0], ids[1]]);

        let pls = export_pls(&playlist, &lib, None);
        assert!(pls.text.contains("NumberOfEntries=2"));
        let parsed = parse_pls(&pls.text);
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.entries[0].location, "/music/rock/a.mp3");
    }

    #[test]
    fn proof4_import_summary_names_truncation_and_skipped() {
        let (lib, _ids) = library_with(&["/music/a.mp3"]);
        let long = "x".repeat(MAX_ENTRY_CHARS + 1);
        let parsed = parse_m3u(&format!("#EXTM3U\na.mp3\n{long}\n"));
        assert_eq!(parsed.skipped_lines, 1);
        let report = resolve_import(&parsed, Path::new("/music"), &lib);
        assert_eq!(report.skipped_lines, 1);
        assert!(!report.truncated);
        let summary = report.summary();
        assert!(summary.contains("1 malformed"), "{summary}");
        // A truncated parse must not summarise as complete.
        let mut parsed = parse_m3u("#EXTM3U\na.mp3\n");
        parsed.truncated = true;
        let report = resolve_import(&parsed, Path::new("/music"), &lib);
        assert!(report.truncated);
        assert!(
            report.summary().contains("truncated"),
            "{}",
            report.summary()
        );
        // Clean import: no truncation/skipped noise.
        let parsed = parse_m3u("#EXTM3U\na.mp3\n");
        let report = resolve_import(&parsed, Path::new("/music"), &lib);
        assert!(!report.summary().contains("truncated"));
        assert!(!report.summary().contains("malformed"));
    }

    #[test]
    fn hostile_input_is_capped_not_panicking() {
        let long = "x".repeat(MAX_ENTRY_CHARS + 1);
        let parsed = parse_m3u(&format!("#EXTM3U\n{long}\nok.mp3\n"));
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.skipped_lines, 1);
        assert_eq!(
            PlaylistFormat::detect(Path::new("a.PLS"), ""),
            Some(PlaylistFormat::Pls)
        );
        assert_eq!(PlaylistFormat::detect(Path::new("a.txt"), "hello"), None);
    }

    #[test]
    fn xspf_round_trip_and_hostile() {
        let (lib, ids) = library_with(&["/music/rock/a & b.mp3", "/music/pop/b.flac"]);
        let mut playlist = Playlist::new("Mix <One>");
        playlist.track_ids = vec![ids[0], 9999, ids[1]];
        let out = export_xspf(&playlist, &lib, Some(Path::new("/music/lists")));
        assert_eq!((out.written, out.skipped_dangling), (2, 1));
        assert!(out.text.contains("Mix &lt;One&gt;"));
        assert!(out.text.contains("../rock/a%20%26%20b.mp3"));
        assert!(out.text.contains("<duration>61400</duration>"));
        assert_eq!(
            PlaylistFormat::detect(Path::new("x.xspf"), ""),
            Some(PlaylistFormat::Xspf)
        );
        let parsed = parse_xspf(&out.text);
        assert_eq!(parsed.name.as_deref(), Some("Mix <One>"));
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.entries[0].duration_secs, Some(61.4));
        let report = resolve_import(&parsed, Path::new("/music/lists"), &lib);
        assert_eq!(report.track_ids, vec![ids[0], ids[1]]);

        // Remote + location-less tracks: preserved / counted.
        let parsed = parse_xspf(
            "<playlist xmlns=\"http://xspf.org/ns/0/\"><trackList>\
             <track><location>https://example.invalid/s.mp3</location><title>S</title></track>\
             <track><title>No location</title></track></trackList></playlist>",
        );
        assert_eq!(parsed.entries.len(), 1);
        assert!(parsed.entries[0].is_remote());
        assert_eq!(parsed.skipped_lines, 1);
    }
}
