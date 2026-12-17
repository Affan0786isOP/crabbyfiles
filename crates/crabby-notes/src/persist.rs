//! Local persistence and markdown import/export.
//!
//! The store file is a small line-oriented text format
//! (`crabby-notes-store v2`; v1 files without revision records
//! still load): one record per line, tab-separated
//! fields, backslash escaping for tabs/newlines/backslashes inside
//! field values. It is diff-friendly, needs no dependencies, and
//! loads strictly: unknown versions, malformed lines, duplicate
//! ids and dangling references are errors, never silent data loss.
//! Saves are atomic (write temp file, then rename).
//!
//! Markdown export writes one `.md` file per note with a small
//! front-matter block (title, notebook, tags, flags, timestamps,
//! attachment metadata). Import reads that front matter back, or
//! falls back to the first `# heading` / file name as the title,
//! so plain markdown files from anywhere import cleanly.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::model::{normalize_tag, Attachment, Id, Note, NoteRevision, Notebook, Store};

#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    Format(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "{e}"),
            StoreError::Format(m) => write!(f, "invalid store file: {m}"),
        }
    }
}
impl std::error::Error for StoreError {}
impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

type Result<T> = std::result::Result<T, StoreError>;

fn fmt_err(msg: impl Into<String>) -> StoreError {
    StoreError::Format(msg.into())
}

// ----- field escaping -----
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape(s: &str) -> Result<String> {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                other => return Err(fmt_err(format!("bad escape \\{:?}", other))),
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

const HEADER: &str = "crabby-notes-store\tv2";
const HEADER_V1: &str = "crabby-notes-store\tv1";

pub fn serialize_store(store: &Store) -> String {
    let mut out = String::new();
    out.push_str(HEADER);
    out.push('\n');
    out.push_str(&format!("next-id\t{}\n", store.next_id));
    for nb in &store.notebooks {
        out.push_str(&format!(
            "notebook\t{}\t{:06x}\t{}\n",
            nb.id,
            nb.color_rgb & 0xff_ffff,
            escape(&nb.name)
        ));
    }
    for note in &store.notes {
        out.push_str(&format!(
            "note\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            note.id,
            note.notebook_id
                .map(|i| i.to_string())
                .unwrap_or_else(|| "-".into()),
            note.pinned as u8,
            note.archived as u8,
            note.trashed as u8,
            note.created_at,
            note.updated_at,
            escape(&note.tags.join(",")),
            escape(&note.title),
        ));
        out.push_str(&format!("body\t{}\t{}\n", note.id, escape(&note.body)));
        // v2: one record per tag (tags may contain commas, which the
        // v1 comma-joined field above cannot represent exactly; the
        // joined field is kept only so the file stays skimmable and
        // is ignored when reading v2).
        for tag in &note.tags {
            out.push_str(&format!("note-tag\t{}\t{}\n", note.id, escape(tag)));
        }
        for att in &note.attachments {
            out.push_str(&format!(
                "attachment\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                note.id,
                att.id,
                att.size_bytes,
                escape(&att.mime),
                escape(att.sha256_hex.as_deref().unwrap_or("-")),
                escape(&att.file_name),
                escape(&att.relative_path),
            ));
        }
    }
    for revision in &store.revisions {
        out.push_str(&format!(
            "revision\t{}\t{}\t{}\t{}\t{}\t{}\n",
            revision.id,
            revision.note_id,
            revision.saved_at,
            revision
                .notebook_id
                .map(|i| i.to_string())
                .unwrap_or_else(|| "-".into()),
            escape(&revision.title),
            escape(&revision.body),
        ));
        // One record per tag: tags may contain commas, so a joined
        // field would not round-trip exactly.
        for tag in &revision.tags {
            out.push_str(&format!("revision-tag\t{}\t{}\n", revision.id, escape(tag)));
        }
        if revision.pinned || revision.label.is_some() {
            out.push_str(&format!(
                "revision-meta\t{}\t{}\t{}\n",
                revision.id,
                revision.pinned as u8,
                escape(revision.label.as_deref().unwrap_or("-")),
            ));
        }
    }
    out
}

fn parse_u64(s: &str, what: &str) -> Result<u64> {
    s.parse().map_err(|_| fmt_err(format!("bad {what}: {s:?}")))
}
fn parse_i64(s: &str, what: &str) -> Result<i64> {
    s.parse().map_err(|_| fmt_err(format!("bad {what}: {s:?}")))
}
fn parse_flag(s: &str) -> Result<bool> {
    match s {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(fmt_err(format!("bad flag: {s:?}"))),
    }
}

pub fn deserialize_store(text: &str) -> Result<Store> {
    let mut lines = text.lines();
    let version2 = match lines.next() {
        // v1 files predate revision history; they load with an
        // empty history and are rewritten as v2 on the next save.
        Some(HEADER) => true,
        Some(HEADER_V1) => false,
        other => {
            return Err(fmt_err(format!(
                "expected {HEADER:?} header, got {other:?}"
            )))
        }
    };
    let mut store = Store::new();
    let mut seen_ids: HashSet<Id> = HashSet::new();
    let mut claim_id = |id: Id| -> Result<()> {
        if id == 0 || !seen_ids.insert(id) {
            return Err(fmt_err(format!("duplicate or zero id {id}")));
        }
        Ok(())
    };
    let mut have_next_id = false;

    for (lineno, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let at = |msg: String| fmt_err(format!("line {}: {msg}", lineno + 2));
        match fields[0] {
            "next-id" if fields.len() == 2 => {
                store.next_id = parse_u64(fields[1], "next-id").map_err(|e| at(e.to_string()))?;
                have_next_id = true;
            }
            "notebook" if fields.len() == 4 => {
                let id = parse_u64(fields[1], "notebook id")?;
                claim_id(id)?;
                let color_rgb = u32::from_str_radix(fields[2], 16)
                    .map_err(|_| at(format!("bad color {:?}", fields[2])))?;
                store.notebooks.push(Notebook {
                    id,
                    name: unescape(fields[3])?,
                    color_rgb,
                });
            }
            "note" if fields.len() == 10 => {
                let id = parse_u64(fields[1], "note id")?;
                claim_id(id)?;
                let notebook_id = if fields[2] == "-" {
                    None
                } else {
                    Some(parse_u64(fields[2], "notebook ref")?)
                };
                // v1: comma-joined tags. v2: exact `note-tag`
                // records follow; the joined field is ignored.
                let mut tags: Vec<String> = if version2 {
                    Vec::new()
                } else {
                    unescape(fields[8])?
                        .split(',')
                        .map(normalize_tag)
                        .filter(|t| !t.is_empty())
                        .collect()
                };
                tags.sort();
                tags.dedup();
                store.notes.push(Note {
                    id,
                    notebook_id,
                    pinned: parse_flag(fields[3])?,
                    archived: parse_flag(fields[4])?,
                    trashed: parse_flag(fields[5])?,
                    created_at: parse_i64(fields[6], "created_at")?,
                    updated_at: parse_i64(fields[7], "updated_at")?,
                    tags,
                    title: unescape(fields[9])?,
                    body: String::new(),
                    attachments: Vec::new(),
                });
            }
            "body" if fields.len() == 3 => {
                let id = parse_u64(fields[1], "body note id")?;
                let note = store
                    .notes
                    .iter_mut()
                    .find(|n| n.id == id)
                    .ok_or_else(|| at(format!("body for unknown note {id}")))?;
                note.body = unescape(fields[2])?;
            }
            "attachment" if fields.len() == 8 => {
                let note_id = parse_u64(fields[1], "attachment note id")?;
                let att_id = parse_u64(fields[2], "attachment id")?;
                claim_id(att_id)?;
                let sha = unescape(fields[5])?;
                let att = Attachment {
                    id: att_id,
                    size_bytes: parse_u64(fields[3], "attachment size")?,
                    mime: unescape(fields[4])?,
                    sha256_hex: if sha == "-" { None } else { Some(sha) },
                    file_name: unescape(fields[6])?,
                    relative_path: unescape(fields[7])?,
                };
                let note = store
                    .notes
                    .iter_mut()
                    .find(|n| n.id == note_id)
                    .ok_or_else(|| at(format!("attachment for unknown note {note_id}")))?;
                note.attachments.push(att);
            }
            "note-tag" if fields.len() == 3 => {
                let id = parse_u64(fields[1], "note-tag note id")?;
                let tag = unescape(fields[2])?;
                let note = store
                    .notes
                    .iter_mut()
                    .find(|n| n.id == id)
                    .ok_or_else(|| at(format!("note-tag for unknown note {id}")))?;
                if !note.tags.contains(&tag) {
                    note.tags.push(tag);
                    note.tags.sort();
                }
            }
            "revision" if fields.len() == 7 => {
                let id = parse_u64(fields[1], "revision id")?;
                claim_id(id)?;
                let notebook_id = if fields[4] == "-" {
                    None
                } else {
                    Some(parse_u64(fields[4], "revision notebook ref")?)
                };
                store.revisions.push(NoteRevision {
                    id,
                    note_id: parse_u64(fields[2], "revision note ref")?,
                    saved_at: parse_i64(fields[3], "revision saved_at")?,
                    notebook_id,
                    title: unescape(fields[5])?,
                    body: unescape(fields[6])?,
                    tags: Vec::new(),
                    label: None,
                    pinned: false,
                });
            }
            "revision-tag" if fields.len() == 3 => {
                let id = parse_u64(fields[1], "revision-tag revision id")?;
                let tag = unescape(fields[2])?;
                let revision = store
                    .revisions
                    .iter_mut()
                    .find(|r| r.id == id)
                    .ok_or_else(|| at(format!("revision-tag for unknown revision {id}")))?;
                revision.tags.push(tag);
            }
            "revision-meta" if fields.len() == 4 => {
                let id = parse_u64(fields[1], "revision-meta revision id")?;
                let revision = store
                    .revisions
                    .iter_mut()
                    .find(|r| r.id == id)
                    .ok_or_else(|| at(format!("revision-meta for unknown revision {id}")))?;
                revision.pinned = parse_flag(fields[2])?;
                let label = unescape(fields[3])?;
                revision.label = (label != "-").then_some(label);
            }
            other => return Err(at(format!("unknown or malformed record {other:?}"))),
        }
    }

    if !have_next_id {
        return Err(fmt_err("missing next-id record"));
    }
    // Referential integrity + next_id must stay ahead of every id.
    let notebook_ids: HashSet<Id> = store.notebooks.iter().map(|n| n.id).collect();
    for note in &store.notes {
        if let Some(nb) = note.notebook_id {
            if !notebook_ids.contains(&nb) {
                return Err(fmt_err(format!(
                    "note {} references missing notebook {nb}",
                    note.id
                )));
            }
        }
    }
    // Revisions must belong to a real note (and notebook, if set),
    // or history would point at content that no longer exists.
    let note_ids: HashSet<Id> = store.notes.iter().map(|n| n.id).collect();
    for revision in &store.revisions {
        if !note_ids.contains(&revision.note_id) {
            return Err(fmt_err(format!(
                "revision {} references missing note {}",
                revision.id, revision.note_id
            )));
        }
        if let Some(nb) = revision.notebook_id {
            if !notebook_ids.contains(&nb) {
                return Err(fmt_err(format!(
                    "revision {} references missing notebook {nb}",
                    revision.id
                )));
            }
        }
    }
    if let Some(max_id) = seen_ids.iter().max() {
        if store.next_id <= *max_id {
            return Err(fmt_err("next-id is not ahead of existing ids"));
        }
    }
    Ok(store)
}

/// Atomic save: write `<path>.tmp`, fsync-free rename over `<path>`.
pub fn save_store(store: &Store, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serialize_store(store))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load_store(path: &Path) -> Result<Store> {
    let text = std::fs::read_to_string(path)?;
    deserialize_store(&text)
}

// ----- markdown import / export -----

/// Filesystem-safe slug for a note title.
pub fn slugify(title: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true; // suppress leading dash
    for ch in title.chars() {
        if ch.is_alphanumeric() {
            slug.extend(ch.to_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.chars().count() >= 60 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "untitled-note".into()
    } else {
        slug
    }
}

/// YAML double-quoted scalar. Escapes everything that could break
/// the one-key-per-line front matter (quotes, backslashes,
/// newlines and other control characters), so a hostile or odd
/// title/tag can never inject extra front-matter keys.
fn yaml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn yaml_unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() < 2 || !s.starts_with('"') || !s.ends_with('"') {
        return s.to_string();
    }
    let inner = &s[1..s.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(c) => out.push(c),
                    None => {
                        out.push_str("\\u");
                        out.push_str(&hex);
                    }
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Split a YAML flow sequence body on commas that are not inside
/// double quotes (exported tags are quoted, so a tag may itself
/// contain commas/brackets). Backslash escapes inside quotes are
/// kept verbatim for `yaml_unquote`.
fn split_flow_items(inner: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if in_quotes => {
                cur.push(ch);
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            '"' => {
                in_quotes = !in_quotes;
                cur.push(ch);
            }
            ',' if !in_quotes => items.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    if !cur.trim().is_empty() || !items.is_empty() {
        items.push(cur);
    }
    items
}

/// RFC 3339 UTC timestamp (`2026-12-17T15:04:05Z`) from Unix
/// seconds, for human-readable front matter alongside the epoch
/// fields the importer round-trips.
fn rfc3339_utc(unix: i64) -> String {
    let secs = unix.rem_euclid(86_400);
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        crate::civil_date(unix),
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// One note as a markdown document with front matter. The body
/// is written verbatim, so checklist items (`- [ ]` / `- [x]`)
/// and `[[wiki links]]` survive export unchanged and re-import
/// as the same markdown source.
pub fn export_note_markdown(store: &Store, note: &Note) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("title: {}\n", yaml_quote(note.display_title())));
    if let Some(nb) = note.notebook_id.and_then(|id| store.notebook(id)) {
        out.push_str(&format!("notebook: {}\n", yaml_quote(&nb.name)));
    }
    if !note.tags.is_empty() {
        let tags: Vec<String> = note.tags.iter().map(|t| yaml_quote(t)).collect();
        out.push_str(&format!("tags: [{}]\n", tags.join(", ")));
    }
    out.push_str(&format!("pinned: {}\n", note.pinned));
    out.push_str(&format!("archived: {}\n", note.archived));
    out.push_str(&format!("created_at: {}\n", note.created_at));
    out.push_str(&format!(
        "created: {}\n",
        yaml_quote(&rfc3339_utc(note.created_at))
    ));
    out.push_str(&format!("updated_at: {}\n", note.updated_at));
    out.push_str(&format!(
        "updated: {}\n",
        yaml_quote(&rfc3339_utc(note.updated_at))
    ));
    for att in &note.attachments {
        out.push_str(&format!(
            "attachment: {} ({} bytes, {})\n",
            yaml_quote(&att.relative_path),
            att.size_bytes,
            att.mime
        ));
    }
    out.push_str("---\n\n");
    out.push_str(&note.body);
    if !note.body.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Parsed import result, ready to insert into a store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedNote {
    pub title: String,
    pub body: String,
    pub notebook_name: Option<String>,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub archived: bool,
    /// Front-matter timestamps, when present and sane. `None`
    /// (plain markdown, or a bogus value) means the import time
    /// is used, as before.
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    /// Attachment records from `attachment:` front-matter lines
    /// (the form [`export_note_markdown`] writes). Files are
    /// copied/registered by
    /// [`import_markdown_dir_with_attachments`]; a plain
    /// [`import_into`] registers the metadata only.
    pub attachments: Vec<ImportedAttachment>,
}

/// One `attachment:` front-matter record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedAttachment {
    pub relative_path: String,
    pub size_bytes: u64,
    pub mime: String,
}

/// Parse `"path" (123 bytes, image/png)` (exporter form).
/// Anything else is `None` — a malformed line never invents an
/// attachment.
fn parse_attachment_line(value: &str) -> Option<ImportedAttachment> {
    let value = value.trim();
    if !value.starts_with('"') {
        return None;
    }
    let mut end = None;
    let mut chars = value.char_indices().skip(1);
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '"' => {
                end = Some(i);
                break;
            }
            _ => {}
        }
    }
    let end = end?;
    let relative_path = yaml_unquote(&value[..=end]);
    if relative_path.is_empty() {
        return None;
    }
    let rest = value[end + 1..]
        .trim()
        .strip_prefix('(')?
        .strip_suffix(')')?;
    let (size, mime) = rest.split_once(',')?;
    let size_bytes: u64 = size.trim().strip_suffix(" bytes")?.trim().parse().ok()?;
    let mime = mime.trim();
    // Strict token/token: the exporter writes mime back into
    // front matter unquoted, so anything else is malformed.
    let mime_ok = mime.split_once('/').is_some_and(|(a, b)| {
        !a.is_empty()
            && !b.is_empty()
            && !b.contains('/')
            && mime
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$&^_.+-/".contains(c))
    });
    if !mime_ok {
        return None;
    }
    Some(ImportedAttachment {
        relative_path,
        size_bytes,
        mime: mime.to_string(),
    })
}

/// Parse an RFC 3339 UTC timestamp (`2023-11-14T22:13:20Z`,
/// optional fractional seconds) to Unix seconds. Only the `Z`
/// form our own exporter writes; anything else is `None`.
fn parse_rfc3339_utc(s: &str) -> Option<i64> {
    let s = yaml_unquote(s);
    let (date, time) = s.split_once('T')?;
    let time = time.strip_suffix('Z')?;
    let time = time.split('.').next()?;
    let mut d = date.split('-');
    let (year, month, day): (i64, i64, i64) = (
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
    );
    if d.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut t = time.split(':');
    let (hh, mm, ss): (i64, i64, i64) = (
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
    );
    if t.next().is_some() || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    // Days since the epoch (Howard Hinnant's civil algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// A front-matter timestamp: epoch seconds, sane range only.
fn parse_epoch(s: &str) -> Option<i64> {
    s.parse::<i64>().ok().filter(|v| *v >= 0)
}

pub fn parse_imported_markdown(text: &str, fallback_title: &str) -> ImportedNote {
    let mut title: Option<String> = None;
    let mut notebook_name = None;
    let mut tags: Vec<String> = Vec::new();
    let mut pinned = false;
    let mut archived = false;
    let mut created_at = None;
    let mut updated_at = None;
    let mut attachments: Vec<ImportedAttachment> = Vec::new();
    let mut body = text;

    if let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    {
        if let Some(end) = rest.find("\n---") {
            let (front, after) = rest.split_at(end);
            for line in front.lines() {
                let Some((key, value)) = line.split_once(':') else {
                    continue;
                };
                let value = value.trim();
                match key.trim() {
                    "title" => title = Some(yaml_unquote(value)),
                    "notebook" => notebook_name = Some(yaml_unquote(value)),
                    "tags" => {
                        let inner = value.trim_start_matches('[').trim_end_matches(']');
                        tags = split_flow_items(inner)
                            .iter()
                            .map(|t| normalize_tag(&yaml_unquote(t)))
                            .filter(|t| !t.is_empty())
                            .collect();
                    }
                    "pinned" => pinned = value == "true",
                    "archived" => archived = value == "true",
                    // Epoch fields are authoritative; the RFC
                    // 3339 `created`/`updated` pair (written by
                    // newer exporters) is the fallback.
                    "created_at" => created_at = parse_epoch(value).or(created_at),
                    "updated_at" => updated_at = parse_epoch(value).or(updated_at),
                    "created" => created_at = created_at.or_else(|| parse_rfc3339_utc(value)),
                    "updated" => updated_at = updated_at.or_else(|| parse_rfc3339_utc(value)),
                    "attachment" => {
                        if let Some(att) = parse_attachment_line(value) {
                            if !attachments
                                .iter()
                                .any(|a| a.relative_path == att.relative_path)
                            {
                                attachments.push(att);
                            }
                        }
                    }
                    _ => {}
                }
            }
            body = after
                .strip_prefix("\n---\n")
                .or_else(|| after.strip_prefix("\n---\r\n"))
                .or_else(|| after.strip_prefix("\n---"))
                .unwrap_or(after);
            body = body.strip_prefix('\n').unwrap_or(body);
        }
    }

    // Title fallback: first H1, then the caller's fallback (file
    // name). An H1 used as the title stays in the body; notes keep
    // their heading when re-exported.
    let title = title
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            body.lines().find_map(|line| {
                line.trim()
                    .strip_prefix("# ")
                    .map(|h| h.trim().to_string())
                    .filter(|h| !h.is_empty())
            })
        })
        .unwrap_or_else(|| fallback_title.to_string());

    tags.sort();
    tags.dedup();
    ImportedNote {
        title,
        body: body.to_string(),
        notebook_name,
        tags,
        pinned,
        archived,
        created_at,
        updated_at,
        attachments,
    }
}

/// Insert an imported note, creating its notebook if needed.
pub fn import_into(store: &mut Store, imported: ImportedNote, now: i64) -> Id {
    let notebook_id = imported.notebook_name.as_ref().map(|name| {
        store
            .notebooks
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(name))
            .map(|n| n.id)
            .unwrap_or_else(|| store.create_notebook(name, 0x64748b))
    });
    let id = store.create_note(&imported.title, &imported.body, notebook_id, now);
    for tag in &imported.tags {
        store.add_tag(id, tag, now);
    }
    store.set_pinned(id, imported.pinned);
    if imported.archived {
        store.set_archived(id, true, now);
    }
    // Register attachment metadata (files themselves are copied
    // by import_markdown_dir_with_attachments; hash is filled
    // there from the copied bytes).
    for att in &imported.attachments {
        let file_name = att
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or(&att.relative_path);
        if let Some(att_id) =
            store.add_attachment(id, file_name, att.size_bytes, None, &att.relative_path, now)
        {
            if let Some(note) = store.notes.iter_mut().find(|n| n.id == id) {
                if let Some(rec) = note.attachments.iter_mut().find(|a| a.id == att_id) {
                    rec.mime = att.mime.clone();
                }
            }
        }
    }
    // Restore the exported timestamps last, after the mutations
    // above bumped `updated_at` to the import time. A lone
    // created/updated fills the other; updated never precedes
    // created.
    if imported.created_at.is_some() || imported.updated_at.is_some() {
        let created = imported.created_at.or(imported.updated_at).unwrap();
        let updated = imported.updated_at.unwrap_or(created).max(created);
        if let Some(note) = store.notes.iter_mut().find(|n| n.id == id) {
            note.created_at = created;
            note.updated_at = updated;
        }
    }
    id
}

fn export_notes_markdown<'a>(
    store: &Store,
    dir: &Path,
    notes: impl Iterator<Item = &'a Note>,
) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let mut used: HashSet<String> = HashSet::new();
    let mut written = Vec::new();
    for note in notes {
        let base = slugify(note.display_title());
        let mut name = format!("{base}.md");
        let mut n = 2;
        while !used.insert(name.clone()) {
            name = format!("{base}-{n}.md");
            n += 1;
        }
        let path = dir.join(name);
        std::fs::write(&path, export_note_markdown(store, note))?;
        written.push(path);
    }
    Ok(written)
}

/// What an export-all run wrote: the note files, the attachment
/// files copied alongside them, and the attachment paths that
/// could not be copied (missing on disk, or an unsafe recorded
/// path). Missing attachments never abort the export — the notes
/// still export and the caller reports the gap honestly.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportReport {
    pub notes: Vec<PathBuf>,
    pub attachments_copied: Vec<PathBuf>,
    pub attachments_missing: Vec<String>,
}

/// A recorded attachment path is only ever copied when it is a
/// plain relative path: no absolute paths, no `..` traversal out
/// of the attachment folder or the export folder.
pub(crate) fn safe_attachment_rel(path: &str) -> Option<PathBuf> {
    let p = Path::new(path);
    if path.is_empty() || p.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for component in p.components() {
        match component {
            std::path::Component::Normal(part) => out.push(part),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// Export every non-trashed note to `<dir>/<slug>.md`, suffixing
/// `-2`, `-3`, … on slug collisions. Returns the written paths.
pub fn export_all_markdown(store: &Store, dir: &Path) -> Result<Vec<PathBuf>> {
    Ok(export_all_markdown_with_attachments(store, dir, None)?.notes)
}

/// Like [`export_all_markdown`], and when `source_root` (the
/// folder the store file lives in, so recorded
/// `attachments/…` paths resolve) is given, also copy each
/// exported note's attachment files to the same relative path
/// inside the export folder — so `![x](attachments/x.png)` in an
/// exported body still resolves. A file shared by several notes
/// is copied once; an already-existing destination is never
/// overwritten (counted as missing so the caller can say so).
pub fn export_all_markdown_with_attachments(
    store: &Store,
    dir: &Path,
    source_root: Option<&Path>,
) -> Result<ExportReport> {
    export_notes_with_attachments(
        store,
        dir,
        store.notes.iter().filter(|n| !n.trashed),
        source_root,
    )
}

/// Shared core of the attachment-copying exports: write each
/// note to `<dir>/<slug>.md` (slug-collision suffixed) and, when
/// `source_root` is given, copy its attachment files to the same
/// relative path inside `dir` under the safety rules documented
/// on [`export_all_markdown_with_attachments`].
fn export_notes_with_attachments<'a>(
    store: &Store,
    dir: &Path,
    notes: impl Iterator<Item = &'a Note>,
    source_root: Option<&Path>,
) -> Result<ExportReport> {
    std::fs::create_dir_all(dir)?;
    let mut report = ExportReport::default();
    let mut used: HashSet<String> = HashSet::new();
    let mut copied: HashSet<PathBuf> = HashSet::new();
    for note in notes {
        let base = slugify(note.display_title());
        let mut name = format!("{base}.md");
        let mut n = 2;
        while !used.insert(name.clone()) {
            name = format!("{base}-{n}.md");
            n += 1;
        }
        let path = dir.join(name);
        std::fs::write(&path, export_note_markdown(store, note))?;
        report.notes.push(path);
        let Some(root) = source_root else { continue };
        for att in &note.attachments {
            let Some(rel) = safe_attachment_rel(&att.relative_path) else {
                report.attachments_missing.push(att.relative_path.clone());
                continue;
            };
            if !copied.insert(rel.clone()) {
                continue; // shared attachment, already copied
            }
            let dest = dir.join(&rel);
            let src = root.join(&rel);
            let copied_ok = !dest.exists()
                && src.is_file()
                && dest
                    .parent()
                    .map(|p| std::fs::create_dir_all(p).is_ok())
                    .unwrap_or(true)
                && std::fs::copy(&src, &dest).is_ok();
            if copied_ok {
                report.attachments_copied.push(dest);
            } else {
                report.attachments_missing.push(att.relative_path.clone());
            }
        }
    }
    Ok(report)
}

/// Export every live note (neither archived nor trashed) to
/// `<dir>/<slug>.md`. Returns the written paths.
pub fn export_live_markdown(store: &Store, dir: &Path) -> Result<Vec<PathBuf>> {
    export_notes_markdown(
        store,
        dir,
        store.notes.iter().filter(|n| !n.trashed && !n.archived),
    )
}

/// Export the live notes of one notebook (archived/trashed notes
/// filed under it stay behind) to `<dir>/<slug>.md`. An unknown
/// notebook id exports nothing and writes no directory.
pub fn export_notebook_markdown(
    store: &Store,
    notebook_id: Id,
    dir: &Path,
) -> Result<Vec<PathBuf>> {
    if store.notebook(notebook_id).is_none() {
        return Ok(Vec::new());
    }
    export_notes_markdown(
        store,
        dir,
        store
            .notes
            .iter()
            .filter(|n| n.notebook_id == Some(notebook_id) && !n.trashed && !n.archived),
    )
}

/// Like [`export_notebook_markdown`] (live notes of one notebook;
/// unknown id exports nothing and writes no directory), and when
/// `source_root` is given, also copy each exported note's
/// attachment files alongside the markdown under the same safety
/// rules as [`export_all_markdown_with_attachments`]: shared
/// files copied once, existing destinations never overwritten,
/// missing or unsafe recorded paths reported by name in the
/// [`ExportReport`], never followed and never fatal. Notes in
/// other notebooks, and archived/trashed notes in this one,
/// contribute no attachments.
pub fn export_notebook_markdown_with_attachments(
    store: &Store,
    notebook_id: Id,
    dir: &Path,
    source_root: Option<&Path>,
) -> Result<ExportReport> {
    if store.notebook(notebook_id).is_none() {
        return Ok(ExportReport::default());
    }
    export_notes_with_attachments(
        store,
        dir,
        store
            .notes
            .iter()
            .filter(|n| n.notebook_id == Some(notebook_id) && !n.trashed && !n.archived),
        source_root,
    )
}

/// Import every `.md` / `.markdown` file directly inside `dir`
/// (sorted by file name for determinism). Returns imported ids.
pub fn import_markdown_dir(store: &mut Store, dir: &Path, now: i64) -> Result<Vec<Id>> {
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let is_md = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
            .unwrap_or(false);
        if is_md && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    let mut ids = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path)?;
        let fallback = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled note")
            .replace(['-', '_'], " ");
        ids.push(import_into(
            store,
            parse_imported_markdown(&text, &fallback),
            now,
        ));
    }
    Ok(ids)
}

/// What an import-with-attachments run did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub note_ids: Vec<Id>,
    pub attachments_copied: Vec<PathBuf>,
    /// Recorded paths not copied: missing in the import folder,
    /// unsafe (absolute/`..`), size mismatch vs front matter, or
    /// a different file already at the destination (never
    /// overwritten). The note still imports; its attachment
    /// record stays, hashless, so the audit can flag it.
    pub attachments_missing: Vec<String>,
}

/// Read `root/rel` only if every component below `root` is a
/// real directory (never a symlink) and the final file is a
/// regular file of exactly `size` bytes. A planted symlink in
/// an import folder must not pull bytes from outside it, and
/// the size check runs on metadata before any bytes are read.
pub(crate) fn read_attachment_source(root: &Path, rel: &Path, size: u64) -> Option<Vec<u8>> {
    let mut cur = root.to_path_buf();
    let mut comps = rel.components().peekable();
    while let Some(comp) = comps.next() {
        cur.push(comp.as_os_str());
        let meta = std::fs::symlink_metadata(&cur).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
        if comps.peek().is_some() {
            if !meta.is_dir() {
                return None;
            }
        } else if !meta.is_file() || meta.len() != size {
            return None;
        }
    }
    std::fs::read(&cur).ok().filter(|b| b.len() as u64 == size)
}

/// Place `bytes` at `root/rel` without ever following a symlink
/// below `root` or overwriting: an existing regular file is
/// kept only if byte-identical; a new file is created with
/// `create_new` under real (non-symlink) parent directories.
pub(crate) fn place_attachment_dest(root: &Path, rel: &Path, bytes: &[u8]) -> bool {
    use std::io::Write;
    // The root itself is the caller's chosen store folder;
    // only components below it are symlink-checked.
    if std::fs::create_dir_all(root).is_err() {
        return false;
    }
    let mut cur = root.to_path_buf();
    let mut comps = rel.components().peekable();
    while let Some(comp) = comps.next() {
        cur.push(comp.as_os_str());
        let last = comps.peek().is_none();
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return false;
                }
                if last {
                    return meta.is_file()
                        && meta.len() == bytes.len() as u64
                        && std::fs::read(&cur).map(|b| b == bytes).unwrap_or(false);
                }
                if !meta.is_dir() {
                    return false;
                }
            }
            Err(_) if !last => {
                if std::fs::create_dir(&cur).is_err() {
                    return false;
                }
            }
            Err(_) => {
                let Ok(mut f) = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&cur)
                else {
                    return false;
                };
                return f.write_all(bytes).is_ok();
            }
        }
    }
    false
}

/// Like [`import_markdown_dir`], and copy each imported note's
/// recorded attachment files from `dir` to the same relative
/// path under `dest_root` (the folder the store file lives in),
/// filling in SHA-256 from the copied bytes. Shared files copy
/// once; an identical destination is kept and hashed, a
/// differing one is never overwritten.
pub fn import_markdown_dir_with_attachments(
    store: &mut Store,
    dir: &Path,
    dest_root: &Path,
    now: i64,
) -> Result<ImportReport> {
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let is_md = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
            .unwrap_or(false);
        if is_md && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    let mut report = ImportReport::default();
    let mut done: HashSet<PathBuf> = HashSet::new();
    for path in files {
        let text = std::fs::read_to_string(&path)?;
        let fallback = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled note")
            .replace(['-', '_'], " ");
        let imported = parse_imported_markdown(&text, &fallback);
        let recorded = imported.attachments.clone();
        let id = import_into(store, imported, now);
        report.note_ids.push(id);
        for att in &recorded {
            let Some(rel) = safe_attachment_rel(&att.relative_path) else {
                report.attachments_missing.push(att.relative_path.clone());
                continue;
            };
            let dest = dest_root.join(&rel);
            let Some(bytes) = read_attachment_source(dir, &rel, att.size_bytes) else {
                report.attachments_missing.push(att.relative_path.clone());
                continue;
            };
            let hash = crate::attachments::sha256_hex(&bytes);
            let dest_ok = place_attachment_dest(dest_root, &rel, &bytes);
            if !dest_ok {
                report.attachments_missing.push(att.relative_path.clone());
                continue;
            }
            if done.insert(rel) {
                report.attachments_copied.push(dest);
            }
            if let Some(note) = store.notes.iter_mut().find(|n| n.id == id) {
                if let Some(rec) = note
                    .attachments
                    .iter_mut()
                    .find(|a| a.relative_path == att.relative_path)
                {
                    rec.sha256_hex = Some(hash);
                }
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::demo_store;

    #[test]
    fn store_roundtrip_preserves_everything() {
        let store = demo_store(1_700_000_000);
        let text = serialize_store(&store);
        let back = deserialize_store(&text).unwrap();
        assert_eq!(back, store);
        // Tricky characters survive escaping.
        let mut s = Store::new();
        let id = s.create_note("Tab\tand\\slash", "line1\nline2\t\\end", None, 5);
        s.add_tag(id, "x", 5);
        let back = deserialize_store(&serialize_store(&s)).unwrap();
        assert_eq!(back.note(id).unwrap().title, "Tab\tand\\slash");
        assert_eq!(back.note(id).unwrap().body, "line1\nline2\t\\end");
    }

    #[test]
    fn revisions_roundtrip_and_v1_files_still_load() {
        let mut s = Store::new();
        let nb = s.create_notebook("Work", 0x2f6fed);
        let id = s.create_note("Draft", "alpha\n", Some(nb), 1_000);
        s.add_tag(id, "deep,work", 1_000);
        s.set_body(id, "beta\n", 2_000); // snapshots the original
        assert_eq!(s.revisions_for(id).len(), 1);
        let back = deserialize_store(&serialize_store(&s)).unwrap();
        assert_eq!(back, s);
        assert_eq!(
            back.revisions_for(id)[0].tags,
            vec!["deep,work".to_string()],
            "comma tags round-trip via revision-tag records"
        );

        // A v1 file (no revision records) loads with empty history.
        let v1 = "crabby-notes-store\tv1\nnext-id\t3\nnotebook\t1\t2f6fed\tWork\nnote\t2\t1\t0\t0\t0\t100\t100\t\tOld note\nbody\t2\tfrom v1\n";
        let loaded = deserialize_store(v1).unwrap();
        assert_eq!(loaded.notes.len(), 1);
        assert!(loaded.revisions.is_empty());
        // ...and reserializes as v2.
        assert!(serialize_store(&loaded).starts_with(HEADER));

        // Dangling revision references are corruption, not history.
        let dangling = format!("{HEADER}\nnext-id\t9\nrevision\t5\t7\t100\t-\tT\tbody\n");
        assert!(deserialize_store(&dangling).is_err());
    }

    #[test]
    fn store_rejects_corruption() {
        assert!(deserialize_store("").is_err());
        assert!(deserialize_store("crabby-notes-store\tv99\n").is_err());
        assert!(
            deserialize_store(&format!("{HEADER}\n")).is_err(),
            "no next-id"
        );
        let dup = format!("{HEADER}\nnext-id\t9\nnotebook\t1\tff0000\tA\nnotebook\t1\t00ff00\tB\n");
        assert!(deserialize_store(&dup).is_err(), "duplicate id");
        let dangling =
            format!("{HEADER}\nnext-id\t9\nnote\t1\t7\t0\t0\t0\t1\t1\t\tT\nbody\t1\tx\n");
        assert!(deserialize_store(&dangling).is_err(), "missing notebook");
        let stale = format!("{HEADER}\nnext-id\t1\nnotebook\t5\tff0000\tA\n");
        assert!(deserialize_store(&stale).is_err(), "next-id behind ids");
    }

    #[test]
    fn save_and_load_file() {
        let dir = std::env::temp_dir().join(format!("crabby-notes-test-{}", std::process::id()));
        let path = dir.join("store.txt");
        let store = demo_store(42);
        save_store(&store, &path).unwrap();
        assert_eq!(load_store(&path).unwrap(), store);
        assert!(
            !path.with_extension("tmp").exists(),
            "temp file renamed away"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn markdown_export_import_roundtrip() {
        let store = demo_store(1_700_000_000);
        let note = store.notes.iter().find(|n| n.pinned).unwrap();
        let md = export_note_markdown(&store, note);
        assert!(md.starts_with("---\n"));
        let imported = parse_imported_markdown(&md, "fallback");
        assert_eq!(imported.title, note.title);
        assert_eq!(imported.notebook_name.as_deref(), Some("Personal"));
        assert_eq!(imported.tags, note.tags);
        assert!(imported.pinned);
        assert!(imported.body.contains("demo data"));
    }

    #[test]
    fn import_preserves_exported_timestamps() {
        // Round trip: exported epoch timestamps survive import,
        // even though tagging/archiving bump updated_at to `now`.
        let mut store = Store::new();
        let id = store.create_note("Old note", "body\n", None, 1_000_000);
        store.add_tag(id, "demo", 1_000_000);
        store.set_archived(id, true, 2_000_000);
        let md = export_note_markdown(&store, store.note(id).unwrap());
        let mut fresh = Store::new();
        let new_id = import_into(&mut fresh, parse_imported_markdown(&md, "x"), 9_999_999);
        let note = fresh.note(new_id).unwrap();
        assert_eq!(note.created_at, 1_000_000);
        assert_eq!(note.updated_at, 2_000_000);
        assert!(note.archived);

        // RFC 3339 fallback (newer exporters), epoch wins when
        // both are present, bogus values fall back to import time.
        let rfc = parse_imported_markdown(
            "---\ntitle: T\ncreated: \"2023-11-14T22:13:20Z\"\nupdated: \"2023-11-15T22:13:20Z\"\n---\n\nbody\n",
            "x",
        );
        assert_eq!(rfc.created_at, Some(1_700_000_000));
        assert_eq!(rfc.updated_at, Some(1_700_086_400));
        let both = parse_imported_markdown(
            "---\ntitle: T\ncreated: \"2023-11-14T22:13:20Z\"\ncreated_at: 42\n---\n\nbody\n",
            "x",
        );
        assert_eq!(both.created_at, Some(42));
        let bogus = parse_imported_markdown(
            "---\ntitle: T\ncreated_at: -5\nupdated_at: soon\ncreated: yesterday\n---\n\nbody\n",
            "x",
        );
        assert_eq!(bogus.created_at, None);
        assert_eq!(bogus.updated_at, None);
        let mut fresh = Store::new();
        let new_id = import_into(&mut fresh, bogus, 777);
        assert_eq!(fresh.note(new_id).unwrap().created_at, 777);

        // updated before created is clamped, lone updated fills
        // created.
        let skewed = parse_imported_markdown(
            "---\ntitle: T\ncreated_at: 500\nupdated_at: 400\n---\n\nbody\n",
            "x",
        );
        let mut fresh = Store::new();
        let new_id = import_into(&mut fresh, skewed, 777);
        let note = fresh.note(new_id).unwrap();
        assert_eq!((note.created_at, note.updated_at), (500, 500));
    }

    #[test]
    fn plain_markdown_import_fallbacks() {
        let with_h1 = parse_imported_markdown("# My Heading\n\nbody\n", "file-name");
        assert_eq!(with_h1.title, "My Heading");
        let bare = parse_imported_markdown("just text\n", "file name");
        assert_eq!(bare.title, "file name");
        assert_eq!(bare.body, "just text\n");
    }

    #[test]
    fn export_dir_and_reimport() {
        let dir = std::env::temp_dir().join(format!("crabby-notes-md-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = demo_store(1_700_000_000);
        let written = export_all_markdown(&store, &dir).unwrap();
        // All non-trashed notes, unique file names.
        assert_eq!(
            written.len(),
            store.notes.iter().filter(|n| !n.trashed).count()
        );
        let mut fresh = Store::new();
        let ids = import_markdown_dir(&mut fresh, &dir, 99).unwrap();
        assert_eq!(ids.len(), written.len());
        assert!(fresh.notes.iter().any(|n| n.pinned));
        assert!(fresh.notebooks.iter().any(|n| n.name == "Personal"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn markdown_export_escapes_front_matter_and_roundtrips() {
        let mut s = Store::new();
        let nb = s.create_notebook("Work \"Q\" \\ notes\npinned: true", 0x2f6fed);
        let id = s.create_note(
            "Title \"x\" \\ y\narchived: true",
            "- [x] done\n- [ ] open\n\nSee [[Other Note]] and [[A|alias]].\n",
            Some(nb),
            1_700_000_000,
        );
        // Tags are stored normalized; commas/brackets/quotes in a
        // tag must not split the flow sequence on re-import.
        s.add_tag(id, "deep,work", 1_700_000_000);
        s.add_tag(id, "a]b\"c", 1_700_000_000);
        let note = s.note(id).unwrap().clone();
        let md = export_note_markdown(&s, &note);
        // No injected front-matter keys: exactly one pinned/archived.
        assert_eq!(md.matches("\npinned:").count(), 1, "{md}");
        assert_eq!(md.matches("\narchived:").count(), 1, "{md}");
        assert!(md.contains("created: \"2023-11-14T22:13:20Z\""), "{md}");
        // Checklist + wiki links verbatim in the body.
        assert!(md.contains("- [x] done\n- [ ] open\n"));
        assert!(md.contains("[[Other Note]] and [[A|alias]]"));
        let imported = parse_imported_markdown(&md, "fallback");
        assert_eq!(imported.title, note.title);
        assert_eq!(
            imported.notebook_name.as_deref(),
            Some("Work \"Q\" \\ notes\npinned: true")
        );
        assert_eq!(imported.tags, note.tags);
        assert!(!imported.pinned && !imported.archived, "no key injection");
        assert_eq!(imported.body, note.body);
        // Unquoted legacy tags still import.
        let legacy = parse_imported_markdown("---\ntitle: T\ntags: [one, two]\n---\n\nbody\n", "f");
        assert_eq!(legacy.tags, vec!["one".to_string(), "two".to_string()]);
    }

    #[test]
    fn notebook_and_live_export_skip_archived_and_trashed() {
        let dir = std::env::temp_dir().join(format!("crabby-notes-nb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Store::new();
        let nb = s.create_notebook("Work", 0x2f6fed);
        let other = s.create_notebook("Home", 0x00aa00);
        let live = s.create_note("Live", "a\n", Some(nb), 10);
        let arch = s.create_note("Archived", "b\n", Some(nb), 10);
        s.set_archived(arch, true, 11);
        let trash = s.create_note("Trashed", "c\n", Some(nb), 10);
        s.trash(trash, 11);
        s.create_note("Elsewhere", "d\n", Some(other), 10);
        s.create_note("Unfiled", "e\n", None, 10);
        let _ = live;

        let written = export_notebook_markdown(&s, nb, &dir.join("nb")).unwrap();
        assert_eq!(written.len(), 1);
        assert!(written[0].ends_with("live.md"));
        // Unknown notebook: no paths, no directory created.
        let missing = dir.join("missing");
        assert!(export_notebook_markdown(&s, 999_999, &missing)
            .unwrap()
            .is_empty());
        assert!(!missing.exists());

        let live_written = export_live_markdown(&s, &dir.join("live")).unwrap();
        assert_eq!(live_written.len(), 3, "live + elsewhere + unfiled");
        // export_all keeps its documented semantics: archived in,
        // trashed out.
        let all_written = export_all_markdown(&s, &dir.join("all")).unwrap();
        assert_eq!(all_written.len(), 4);

        // Notebook export re-imports into the same notebook name.
        let mut fresh = Store::new();
        let ids = import_markdown_dir(&mut fresh, &dir.join("nb"), 99).unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(fresh.notes[0].title, "Live");
        assert!(fresh.notebooks.iter().any(|n| n.name == "Work"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_copies_attachments_and_reports_missing() {
        let root = std::env::temp_dir().join(format!("crabby-notes-att-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store_dir = root.join("store");
        let export_dir = root.join("export");
        std::fs::create_dir_all(store_dir.join("attachments")).unwrap();
        std::fs::write(store_dir.join("attachments/chart.png"), b"png-bytes").unwrap();

        let mut store = Store::new();
        let a = store.create_note("With chart", "![c](attachments/chart.png)\n", None, 10);
        store.add_attachment(a, "chart.png", 9, None, "attachments/chart.png", 10);
        // Same file attached to a second note: copied once.
        let b = store.create_note("Also chart", "see chart\n", None, 11);
        store.add_attachment(b, "chart.png", 9, None, "attachments/chart.png", 11);
        // Missing on disk and an unsafe recorded path: reported,
        // never abort the export, never escape the folders.
        let c = store.create_note("Gaps", "x\n", None, 12);
        store.add_attachment(c, "gone.pdf", 3, None, "attachments/gone.pdf", 12);
        store.add_attachment(c, "evil", 3, None, "../evil.txt", 12);
        // Trashed notes export nothing, attachments included.
        let d = store.create_note("Trashed", "x\n", None, 13);
        store.add_attachment(d, "chart.png", 9, None, "attachments/chart.png", 13);
        store.trash(d, 14);

        let report =
            export_all_markdown_with_attachments(&store, &export_dir, Some(&store_dir)).unwrap();
        assert_eq!(report.notes.len(), 3);
        assert_eq!(
            report.attachments_copied,
            vec![export_dir.join("attachments/chart.png")]
        );
        assert_eq!(
            std::fs::read(export_dir.join("attachments/chart.png")).unwrap(),
            b"png-bytes"
        );
        assert_eq!(
            report.attachments_missing,
            vec![
                "attachments/gone.pdf".to_string(),
                "../evil.txt".to_string()
            ]
        );
        assert!(!root.join("evil.txt").exists());

        // Re-export into the same folder never overwrites the
        // attachment already there.
        std::fs::write(export_dir.join("attachments/chart.png"), b"keep me").unwrap();
        let again =
            export_all_markdown_with_attachments(&store, &export_dir, Some(&store_dir)).unwrap();
        assert!(again.attachments_copied.is_empty());
        assert_eq!(
            std::fs::read(export_dir.join("attachments/chart.png")).unwrap(),
            b"keep me"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn notebook_export_copies_attachments_and_reports_missing() {
        let root = std::env::temp_dir().join(format!("crabby-notes-nb-att-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store_dir = root.join("store");
        let export_dir = root.join("export");
        std::fs::create_dir_all(store_dir.join("attachments")).unwrap();
        std::fs::write(store_dir.join("attachments/chart.png"), b"png-bytes").unwrap();
        std::fs::write(store_dir.join("attachments/other.png"), b"other").unwrap();

        let mut store = Store::new();
        let work = store.create_notebook("Work", 0x2f6fed);
        let home = store.create_notebook("Home", 0x00aa00);
        let a = store.create_note(
            "With chart",
            "![c](attachments/chart.png)\n",
            Some(work),
            10,
        );
        store.add_attachment(a, "chart.png", 9, None, "attachments/chart.png", 10);
        store.add_attachment(a, "gone.pdf", 3, None, "attachments/gone.pdf", 10);
        store.add_attachment(a, "evil", 3, None, "../evil.txt", 10);
        // Archived in the same notebook and live in another
        // notebook: neither exports, attachments included.
        let b = store.create_note("Archived", "x\n", Some(work), 11);
        store.add_attachment(b, "other.png", 5, None, "attachments/other.png", 11);
        store.set_archived(b, true, 12);
        let c = store.create_note("Elsewhere", "x\n", Some(home), 13);
        store.add_attachment(c, "other.png", 5, None, "attachments/other.png", 13);

        let report =
            export_notebook_markdown_with_attachments(&store, work, &export_dir, Some(&store_dir))
                .unwrap();
        assert_eq!(report.notes.len(), 1);
        assert_eq!(
            report.attachments_copied,
            vec![export_dir.join("attachments/chart.png")]
        );
        assert_eq!(
            std::fs::read(export_dir.join("attachments/chart.png")).unwrap(),
            b"png-bytes"
        );
        assert!(!export_dir.join("attachments/other.png").exists());
        assert_eq!(
            report.attachments_missing,
            vec![
                "attachments/gone.pdf".to_string(),
                "../evil.txt".to_string()
            ]
        );
        assert!(!root.join("evil.txt").exists());

        // Unknown notebook: empty report, no directory created.
        let missing_dir = root.join("nope");
        let report = export_notebook_markdown_with_attachments(
            &store,
            999_999,
            &missing_dir,
            Some(&store_dir),
        )
        .unwrap();
        assert_eq!(report, ExportReport::default());
        assert!(!missing_dir.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn import_copies_attachments_and_reports_gaps() {
        let root =
            std::env::temp_dir().join(format!("crabby-notes-imp-att-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("export");
        let dest = root.join("store");
        std::fs::create_dir_all(src.join("attachments")).unwrap();
        std::fs::write(src.join("attachments/chart.png"), b"png-bytes").unwrap();
        // Exporter-form front matter: one good, one missing, one unsafe, one malformed.
        std::fs::write(src.join("with-chart.md"),
            "---\ntitle: \"With chart\"\nattachment: \"attachments/chart.png\" (9 bytes, image/png)\nattachment: \"attachments/gone.pdf\" (3 bytes, application/pdf)\nattachment: \"../evil.txt\" (3 bytes, text/plain)\nattachment: not-a-record\n---\n\n![c](attachments/chart.png)\n").unwrap();
        let mut store = Store::new();
        let report = import_markdown_dir_with_attachments(&mut store, &src, &dest, 100).unwrap();
        assert_eq!(report.note_ids.len(), 1);
        assert_eq!(
            report.attachments_copied,
            vec![dest.join("attachments/chart.png")]
        );
        assert_eq!(
            report.attachments_missing,
            vec![
                "attachments/gone.pdf".to_string(),
                "../evil.txt".to_string()
            ]
        );
        assert_eq!(
            std::fs::read(dest.join("attachments/chart.png")).unwrap(),
            b"png-bytes"
        );
        assert!(!root.join("evil.txt").exists());
        let note = store.note(report.note_ids[0]).unwrap();
        assert_eq!(note.attachments.len(), 3);
        let chart = &note.attachments[0];
        assert_eq!(chart.mime, "image/png");
        assert_eq!(
            chart.sha256_hex.as_deref(),
            Some(crate::attachments::sha256_hex(b"png-bytes").as_str())
        );
        assert!(note.attachments[1].sha256_hex.is_none());
        // Differing destination is never overwritten; size mismatch is missing.
        std::fs::write(dest.join("attachments/chart.png"), b"different!").unwrap();
        let mut store2 = Store::new();
        let again = import_markdown_dir_with_attachments(&mut store2, &src, &dest, 200).unwrap();
        assert!(again.attachments_copied.is_empty());
        assert!(again
            .attachments_missing
            .contains(&"attachments/chart.png".to_string()));
        assert_eq!(
            std::fs::read(dest.join("attachments/chart.png")).unwrap(),
            b"different!"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn import_refuses_symlinked_attachment_paths() {
        let root =
            std::env::temp_dir().join(format!("crabby-notes-imp-sym-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("export");
        let dest = root.join("store");
        std::fs::create_dir_all(src.join("attachments")).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        // Source symlink pointing outside the import folder.
        std::fs::write(root.join("secret.txt"), b"secret").unwrap();
        std::os::unix::fs::symlink(root.join("secret.txt"), src.join("attachments/leak.txt"))
            .unwrap();
        // Destination symlink pointing outside the store root.
        std::fs::create_dir_all(dest.join("attachments")).unwrap();
        std::os::unix::fs::symlink(root.join("victim.txt"), dest.join("attachments/plant.txt"))
            .unwrap();
        std::fs::write(src.join("attachments/plant.txt"), b"planted").unwrap();
        std::fs::write(src.join("n.md"),
            "---\ntitle: \"N\"\nattachment: \"attachments/leak.txt\" (6 bytes, text/plain)\nattachment: \"attachments/plant.txt\" (7 bytes, text/plain)\n---\n\nbody\n").unwrap();
        let mut store = Store::new();
        let report = import_markdown_dir_with_attachments(&mut store, &src, &dest, 100).unwrap();
        assert!(report.attachments_copied.is_empty(), "{report:?}");
        assert_eq!(report.attachments_missing.len(), 2);
        assert!(!dest.join("attachments/leak.txt").exists());
        assert!(!root.join("victim.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn slugify_cases() {
        assert_eq!(slugify("Hello, World!"), "hello-world");
        assert_eq!(slugify("  --  "), "untitled-note");
        assert_eq!(slugify("Café notes"), "café-notes");
    }
}
