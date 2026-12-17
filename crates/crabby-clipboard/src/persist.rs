//! History persistence: line-oriented store with durable
//! atomic save and per-line corruption recovery. Sensitive
//! entries are **never written** (privacy default, labelled
//! in the UI), and a sensitive-looking entry found in a
//! hand-edited store is dropped on load rather than
//! resurrected into memory. The file is plain text with
//! backslash-escaped entry bodies; point `--store` somewhere
//! private. On Unix it is created owner-only (`0600`) from
//! the first byte, fsynced, renamed over the old store, and
//! the parent directory is fsynced so a crash cannot leave
//! a torn or vanished history.
//!
//! Format (v2, written now; v1 still loads):
//! ```text
//! crabby-clipboard-history 2
//! entry <id> <created_unix> <pinned 0|1> <copy_count> <source> <escaped text>
//! ```
//! v1 lines omit `<source>`; those entries load as
//! `Source::Captured` (the only thing v1 could record).
//! Escapes: `\\`, `\n`, `\r`, `\t`, and `\xNN` for other
//! control characters, so raw ESC/NUL bytes never reach the
//! file. Kind/sensitivity are recomputed on load rather
//! than trusted from disk.
//!
//! Recovery: a bad header is the only fatal parse error for
//! a single file. Every save also writes the same serialised
//! history to a last-good backup (`<store>.bak`, same atomic
//! owner-only write, sensitive entries withheld from both),
//! and a load whose primary file is missing, oversized or
//! fatally corrupt falls back to that backup instead of
//! starting empty. A primary that parses at all always wins
//! over the backup, even with skipped lines: it is newer.
//! Individual corrupt lines (bad fields, bad escapes,
//! invalid UTF-8, unknown source, empty/oversized text)
//! are skipped and counted in [`LoadReport`] instead of
//! losing the whole history, and duplicate ids/texts are
//! merged by the model. The next save rewrites the store
//! without the skipped lines, so callers should surface
//! the report (the GUI does, in its status line). Loads
//! are bounded ([`MAX_STORE_BYTES`], [`MAX_STORE_ENTRIES`])
//! so a hostile or runaway file cannot exhaust memory;
//! pinned entries still bypass the history cap, as before.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::{classify, looks_sensitive, Entry, History, Source, MAX_ENTRY_BYTES};

/// Header written by current versions.
pub const HEADER: &str = "crabby-clipboard-history 2";
/// Header of the previous format; still accepted on load.
pub const HEADER_V1: &str = "crabby-clipboard-history 1";
/// Refuse to read a store larger than this. The history cap
/// (200 unpinned x 256 KiB) plus pinned entries fits well
/// inside it; anything bigger is not a store we wrote.
pub const MAX_STORE_BYTES: u64 = 64 * 1024 * 1024;
/// Most entries a single load will consider; further valid
/// lines are counted as skipped. Pinned entries are exempt
/// from the history cap, so this is the load-side bound.
pub const MAX_STORE_ENTRIES: usize = 5_000;
/// Longest line that can hold a valid entry: every byte of a
/// max-size entry escaped as `\xNN` (4x) plus field overhead.
const MAX_LINE_BYTES: usize = 4 * MAX_ENTRY_BYTES + 1024;
/// Line numbers retained in a [`LoadReport`]; the total is
/// always exact even when the list is truncated.
const MAX_REPORTED_SKIPS: usize = 100;

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            _ => out.push(c),
        }
    }
    out
}

fn unescape(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                let byte =
                    u8::from_str_radix(&hex, 16).map_err(|_| format!("bad escape \\x{hex}"))?;
                // Only control characters are written this
                // way; anything else is a corrupt/hand-made
                // line, not text we should invent.
                if byte >= 0x20 && byte != 0x7f {
                    return Err(format!("bad escape \\x{hex}"));
                }
                out.push(byte as char);
            }
            other => return Err(format!("bad escape \\{}", other.unwrap_or(' '))),
        }
    }
    Ok(out)
}

/// Serialise as v2, skipping sensitive entries. Returns the
/// text and how many sensitive entries were withheld.
pub fn serialize_history(history: &History) -> (String, usize) {
    let mut out = String::from(HEADER);
    out.push('\n');
    let mut withheld = 0;
    for e in &history.entries {
        if e.sensitive || looks_sensitive(&e.text) {
            withheld += 1;
            continue;
        }
        out.push_str(&format!(
            "entry {} {} {} {} {} {}\n",
            e.id,
            e.created_unix,
            if e.pinned { 1 } else { 0 },
            e.copy_count,
            e.source.token(),
            escape(&e.text)
        ));
    }
    (out, withheld)
}

/// Outcome of a recovering load: the history plus exactly
/// what was dropped and why, so callers can tell the user
/// instead of silently discarding lines on the next save.
#[derive(Clone, Debug)]
pub struct LoadReport {
    pub history: History,
    /// Store format version that was read (1 or 2).
    pub version: u32,
    /// Corrupt/invalid lines skipped (exact total).
    pub skipped_total: usize,
    /// First [`MAX_REPORTED_SKIPS`] skipped line numbers
    /// (1-based, header is line 1).
    pub skipped_lines: Vec<usize>,
    /// Sensitive-looking entries found in the file and
    /// dropped rather than loaded.
    pub sensitive_dropped: usize,
    /// Entries dropped because their id or exact text was
    /// already present (pin/copy-count merged).
    pub duplicates_dropped: usize,
    /// The primary store could not be read at all and this
    /// history came from its last-good backup instead. The
    /// corrupt primary was left untouched; the next save
    /// rewrites both files.
    pub recovered_from_backup: bool,
    /// Why the primary store failed, when
    /// `recovered_from_backup` is set. Contains the path and
    /// the failure kind only, never store contents.
    pub primary_error: Option<String>,
}

impl LoadReport {
    /// Anything at all was dropped while loading.
    pub fn dropped_anything(&self) -> bool {
        self.skipped_total > 0 || self.sensitive_dropped > 0 || self.duplicates_dropped > 0
    }
}

fn parse_entry(line: &str, version: u32) -> Option<Entry> {
    let fields = if version == 2 { 7 } else { 6 };
    let mut parts = line.splitn(fields, ' ');
    if parts.next() != Some("entry") {
        return None;
    }
    let id: u64 = parts.next()?.parse().ok()?;
    if id == 0 {
        return None;
    }
    let created_unix: i64 = parts.next()?.parse().ok()?;
    let pinned = match parts.next() {
        Some("1") => true,
        Some("0") => false,
        _ => return None,
    };
    let copy_count: u32 = parts.next()?.parse().ok()?;
    let source = if version == 2 {
        Source::from_token(parts.next()?)?
    } else {
        Source::Captured
    };
    let text = unescape(parts.next()?).ok()?;
    if text.trim().is_empty() || text.len() > MAX_ENTRY_BYTES {
        return None;
    }
    Some(Entry {
        id,
        kind: classify(&text),
        sensitive: looks_sensitive(&text),
        text,
        pinned,
        created_unix,
        source,
        copy_count,
    })
}

/// Shared recovering parser. Lines arrive as `Option<&str>`:
/// `None` marks a line that was not valid UTF-8 (only
/// possible on the byte-oriented file path).
fn parse_lines<'a, I>(mut lines: I) -> Result<LoadReport, String>
where
    I: Iterator<Item = Option<&'a str>>,
{
    let header = lines.next().flatten().unwrap_or("");
    let version = match header.trim().trim_start_matches('\u{feff}').trim() {
        h if h == HEADER => 2,
        h if h == HEADER_V1 => 1,
        _ => return Err("not a crabby-clipboard history file (bad header)".into()),
    };
    let mut report = LoadReport {
        history: History::default(),
        version,
        skipped_total: 0,
        skipped_lines: Vec::new(),
        sensitive_dropped: 0,
        duplicates_dropped: 0,
        recovered_from_backup: false,
        primary_error: None,
    };
    let mut entries: Vec<Entry> = Vec::new();
    for (index, line) in lines.enumerate() {
        let line_no = index + 2;
        let skip = |report: &mut LoadReport| {
            report.skipped_total += 1;
            if report.skipped_lines.len() < MAX_REPORTED_SKIPS {
                report.skipped_lines.push(line_no);
            }
        };
        let Some(line) = line else {
            skip(&mut report);
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        if line.len() > MAX_LINE_BYTES || entries.len() >= MAX_STORE_ENTRIES {
            skip(&mut report);
            continue;
        }
        match parse_entry(line, version) {
            Some(entry) if entry.sensitive => {
                // Never resurrect a secret from disk: the
                // store should never have contained it.
                report.sensitive_dropped += 1;
            }
            Some(entry) => entries.push(entry),
            None => skip(&mut report),
        }
    }
    report.duplicates_dropped = report.history.load_entries(entries);
    Ok(report)
}

/// Parse a store, recovering every readable entry. Only a
/// bad header (or an oversized input) is an error; corrupt
/// entry lines are skipped. Use
/// [`deserialize_history_with_report`] to see what dropped.
pub fn deserialize_history(text: &str) -> Result<History, String> {
    Ok(deserialize_history_with_report(text)?.history)
}

pub fn deserialize_history_with_report(text: &str) -> Result<LoadReport, String> {
    if text.len() as u64 > MAX_STORE_BYTES {
        return Err(format!(
            "history store is {} bytes; the limit is {MAX_STORE_BYTES}",
            text.len()
        ));
    }
    parse_lines(text.lines().map(Some))
}

/// The last-good backup kept beside a store: the store's
/// full file name with `.bak` appended, so `history.crabby`
/// backs up to `history.crabby.bak` (never replacing an
/// extension another file might own). Deleting a store to
/// erase history means deleting this file too; an in-app
/// clear empties both.
pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    PathBuf::from(name)
}

/// Durably save: unique temp file in the same directory
/// (owner-only from creation on Unix), write + fsync,
/// rename over the store, fsync the directory, then the
/// same write to the last-good backup ([`backup_path`]).
/// The primary is written first, so it is never older than
/// the backup; if the backup write fails the error says so
/// explicitly (the primary did save, the recovery copy is
/// stale, and the next save refreshes it). A failure of the
/// primary write removes the temp file and leaves both old
/// files intact. Returns how many sensitive entries were
/// withheld from both files.
pub fn save_history(history: &History, path: &Path) -> Result<usize, String> {
    let (text, withheld) = serialize_history(history);
    // Never write a store our own loader would refuse:
    // pinned entries are exempt from the model's caps, so
    // enough large pins can serialise past the load bound.
    // Refuse before touching either file, leaving the
    // previous (loadable) store and backup intact.
    if text.len() as u64 > MAX_STORE_BYTES {
        return Err(format!(
            "history serialises to {} bytes, over the {MAX_STORE_BYTES}-byte store limit              (pinned entries are exempt from the caps); nothing was written —              unpin or delete large entries and save again",
            text.len()
        ));
    }
    write_store_file(path, &text)?;
    let backup = backup_path(path);
    write_store_file(&backup, &text).map_err(|e| {
        format!(
            "primary store {} saved, but its backup {} could not be updated ({e}); \
             the recovery copy is stale until the next save",
            path.display(),
            backup.display()
        )
    })?;
    Ok(withheld)
}

/// One durable atomic file write; see [`save_history`].
fn write_store_file(path: &Path, text: &str) -> Result<(), String> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => Path::new(".").to_path_buf(),
    };
    std::fs::create_dir_all(&parent)
        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "clipboard".into());
    let tmp = parent.join(format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let write_tmp = |tmp: &Path| -> Result<(), String> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // The store is plain text: owner-only from the first
        // byte, not chmodded after the content lands.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(tmp)
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        file.write_all(text.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))
    };
    if let Err(e) = write_tmp(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot rename to {}: {e}", path.display()));
    }
    // Make the rename itself durable. Best-effort: some
    // filesystems refuse directory fsync, and the store is
    // already correctly in place either way.
    #[cfg(unix)]
    {
        if let Ok(dir) = std::fs::File::open(&parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

pub fn load_history(path: &Path) -> Result<History, String> {
    Ok(load_history_with_report(path)?.history)
}

/// Load a store file with recovery. The size bound is
/// checked from metadata before reading, and lines are
/// decoded individually so one invalid-UTF-8 line cannot
/// lose the rest of the history. If the primary file cannot
/// be read at all (missing, oversized, bad header, I/O
/// error), its last-good backup ([`backup_path`]) is tried
/// and the report is marked `recovered_from_backup`; the
/// primary is left exactly as found. Only when the backup
/// also fails is the primary's error returned.
pub fn load_history_with_report(path: &Path) -> Result<LoadReport, String> {
    match load_one_store(path) {
        Ok(report) => Ok(report),
        Err(primary_error) => match load_one_store(&backup_path(path)) {
            Ok(mut report) => {
                report.recovered_from_backup = true;
                report.primary_error = Some(primary_error);
                Ok(report)
            }
            Err(_) => Err(primary_error),
        },
    }
}

/// How a session (GUI window or agent host) should start
/// from a store path: the one decision every loader must
/// make identically, so no host can start empty with saving
/// on over a store it never read.
#[derive(Clone, Debug)]
pub enum SessionLoad {
    /// Neither the primary nor its backup exists yet:
    /// empty history, saving on, first save creates both.
    Fresh,
    /// A history was read, from the primary or (marked in
    /// the report) recovered from the last-good backup.
    /// Saving stays on; the next save rewrites both files.
    Loaded(LoadReport),
    /// Something exists at the primary or backup path but
    /// neither could be read. The files must be left
    /// untouched and saving disabled for the session, or
    /// the first mutation would overwrite the only copies
    /// (including a corrupt backup whose primary is gone).
    /// Carries the primary's error, contents-free.
    Unreadable(String),
}

impl SessionLoad {
    /// Whether this session may save back to the store.
    pub fn saving_enabled(&self) -> bool {
        !matches!(self, SessionLoad::Unreadable(_))
    }
}

/// Load a store for a new session, classifying the outcome
/// as [`SessionLoad`]. This is the loader both the GUI and
/// the agent host use; calling
/// [`load_history_with_report`] only when the primary
/// exists would skip backup recovery for a missing primary
/// and then let the first save clobber the backup.
pub fn load_history_for_session(path: &Path) -> SessionLoad {
    match load_history_with_report(path) {
        Ok(report) => SessionLoad::Loaded(report),
        Err(e) => {
            // Fresh only when both files are provably
            // absent. Any other metadata outcome (present,
            // or an error that is not NotFound, e.g. a
            // permission failure) means something may be
            // there that we could not read: refuse to save
            // over it.
            let absent = |p: &Path| {
                matches!(
                    std::fs::symlink_metadata(p),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound
                )
            };
            if absent(path) && absent(&backup_path(path)) {
                SessionLoad::Fresh
            } else {
                SessionLoad::Unreadable(e)
            }
        }
    }
}

fn load_one_store(path: &Path) -> Result<LoadReport, String> {
    let metadata =
        std::fs::metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if metadata.len() > MAX_STORE_BYTES {
        return Err(format!(
            "history store {} is {} bytes; the limit is {MAX_STORE_BYTES}",
            path.display(),
            metadata.len()
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() as u64 > MAX_STORE_BYTES {
        return Err(format!(
            "history store {} grew past the {MAX_STORE_BYTES}-byte limit while reading",
            path.display()
        ));
    }
    // Split on \n, tolerating \r\n; a trailing line without
    // a newline (torn final write) still gets its chance.
    let lines = bytes.split(|b| *b == b'\n').map(|raw| {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        std::str::from_utf8(raw).ok()
    });
    parse_lines(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AddOutcome;

    fn secret() -> String {
        ["ghp", "_1234567890abcdefghij"].concat()
    }

    #[test]
    fn roundtrip_v2_preserves_source_pin_and_copies() {
        let mut h = History::default();
        h.add("line one\nline two\ttabbed \\ slash", Source::Manual, 100);
        h.add("https://example.com", Source::Captured, 200);
        h.add(&secret(), Source::Captured, 300);
        if let AddOutcome::Added(id) = h.add("pinned note", Source::Agent, 400) {
            h.toggle_pin(id);
            h.record_copy(id);
            h.record_copy(id);
        }
        let (text, withheld) = serialize_history(&h);
        assert_eq!(withheld, 1);
        assert!(text.starts_with(HEADER), "writes v2: {text}");
        assert!(!text.contains("ghp_"), "secret must not reach disk");
        let report = deserialize_history_with_report(&text).unwrap();
        assert_eq!(report.version, 2);
        assert!(!report.dropped_anything(), "{report:?}");
        let back = report.history;
        assert_eq!(back.entries.len(), 3);
        assert!(back
            .entries
            .iter()
            .any(|e| e.text.contains("line two\ttabbed")));
        let pinned = back.entries.iter().find(|e| e.pinned).unwrap();
        assert_eq!(pinned.source, Source::Agent, "source survives the store");
        assert_eq!(pinned.copy_count, 2);
        assert_eq!(
            back.entries
                .iter()
                .find(|e| e.text.contains("line two"))
                .unwrap()
                .source,
            Source::Manual
        );
        // Defense in depth: an entry whose sensitive flag was
        // lost (legacy/hand-edited) is still withheld, because
        // serialisation re-detects instead of trusting the flag.
        let mut rogue = History::default();
        rogue.insert_entry(Entry {
            id: 99,
            text: ["sk", "-1234567890abcdef1234567890"].concat(),
            kind: crate::model::EntryKind::Text,
            pinned: false,
            created_unix: 500,
            source: Source::Captured,
            sensitive: false,
            copy_count: 0,
        });
        assert!(rogue.entries[0].sensitive, "insert re-detects");
        let (rogue_text, rogue_withheld) = serialize_history(&rogue);
        assert_eq!(rogue_withheld, 1);
        assert!(!rogue_text.contains("1234567890abcdef"));
    }

    #[test]
    fn v1_store_still_loads_as_captured() {
        let text = "crabby-clipboard-history 1\n\
                    entry 7 100 1 3 pinned old note\n\
                    entry 9 200 0 0 https://example.com\n";
        let report = deserialize_history_with_report(text).unwrap();
        assert_eq!(report.version, 1);
        assert_eq!(report.history.entries.len(), 2);
        assert!(report
            .history
            .entries
            .iter()
            .all(|e| e.source == Source::Captured));
        assert_eq!(report.history.pinned_count(), 1);
        // Re-saving upgrades the file to v2.
        let (upgraded, _) = serialize_history(&report.history);
        assert!(upgraded.starts_with(HEADER));
    }

    #[test]
    fn corrupt_lines_recover_instead_of_losing_history() {
        let oversized = "x".repeat(MAX_ENTRY_BYTES + 1);
        let text = format!(
            "{HEADER}\n\
             entry 1 100 0 0 manual first good\n\
             entry x 100 0 0 bad id\n\
             entry 2 200 0 0 manual bad \\q escape\n\
             entry 3 300 0 0 nowhere unknown source\n\
             entry 0 300 0 0 manual zero id\n\
             entry 4 400 0 0 manual {oversized}\n\
             entry 5 500 0 0 manual    \n\
             garbage line\n\
             \n\
             entry 6 600 1 2 manual last good\n"
        );
        let report = deserialize_history_with_report(&text).unwrap();
        let texts: Vec<&str> = report
            .history
            .entries
            .iter()
            .map(|e| e.text.as_str())
            .collect();
        assert_eq!(texts, ["last good", "first good"]);
        assert_eq!(report.skipped_total, 7);
        assert_eq!(report.skipped_lines, [3, 4, 5, 6, 7, 8, 9]);
        assert!(report.dropped_anything());
        // A bad header is still fatal: it is not our file.
        assert!(deserialize_history("nope").is_err());
        assert!(deserialize_history("crabby-clipboard-history 99\n").is_err());
        assert!(deserialize_history("").is_err());
        // BOM and CRLF from a Windows editor still load.
        let crlf = format!("\u{feff}{HEADER}\r\nentry 1 100 0 0 manual hi\r\n");
        assert_eq!(deserialize_history(&crlf).unwrap().entries.len(), 1);
    }

    #[test]
    fn duplicates_merge_and_sensitive_on_disk_is_dropped() {
        let text = format!(
            "{HEADER}\n\
             entry 5 500 0 1 captured same text\n\
             entry 3 300 1 9 manual same text\n\
             entry 7 700 0 0 captured same id newer\n\
             entry 7 650 0 0 captured same id older\n\
             entry 8 800 0 0 captured {}\n\
             entry 9 900 0 0 captured ordinary\n",
            secret()
        );
        let report = deserialize_history_with_report(&text).unwrap();
        assert_eq!(report.sensitive_dropped, 1);
        assert_eq!(report.duplicates_dropped, 2);
        assert_eq!(report.history.entries.len(), 3);
        let merged = report
            .history
            .entries
            .iter()
            .find(|e| e.text == "same text")
            .unwrap();
        assert!(merged.pinned, "pin from the dropped duplicate survives");
        assert_eq!(merged.copy_count, 9);
        assert!(
            report.history.entries.iter().all(|e| !e.sensitive),
            "secret in the file is not resurrected"
        );
        // Next id is past every id seen, duplicates included.
        let mut history = report.history;
        assert!(matches!(
            history.add("fresh", Source::Manual, 1000),
            AddOutcome::Added(id) if id > 9
        ));
    }

    #[test]
    fn control_characters_escape_and_roundtrip() {
        let mut h = History::default();
        h.add(
            "bell\u{7} esc\u{1b}[31m nul\u{0} del\u{7f}",
            Source::Manual,
            100,
        );
        let (text, _) = serialize_history(&h);
        assert!(!text.contains('\u{1b}'), "no raw ESC in store: {text:?}");
        assert!(!text.contains('\u{0}'));
        assert!(text.contains("\\x1b") && text.contains("\\x00"));
        let back = deserialize_history(&text).unwrap();
        assert_eq!(back.entries[0].text, h.entries[0].text);
        // \x escapes for printable characters are not ours.
        let forged = format!("{HEADER}\nentry 1 100 0 0 manual \\x41\n");
        let report = deserialize_history_with_report(&forged).unwrap();
        assert_eq!(report.skipped_total, 1);
        assert!(report.history.entries.is_empty());
    }

    #[test]
    fn load_bounds_entries_and_reports_truncation() {
        let mut text = String::from(HEADER);
        text.push('\n');
        for i in 0..(MAX_STORE_ENTRIES + 5) {
            text.push_str(&format!("entry {} {} 0 0 manual note {i}\n", i + 1, i));
        }
        let report = deserialize_history_with_report(&text).unwrap();
        assert_eq!(report.skipped_total, 5, "lines past the entry bound");
        // History cap still applies to the unpinned survivors.
        assert_eq!(report.history.entries.len(), crate::model::DEFAULT_CAP);
    }

    #[test]
    fn save_load_file_roundtrip_permissions_and_no_temp_left() {
        let dir = std::env::temp_dir().join(format!(
            "crabby-clipboard-persist-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("nested").join("history.crabby");
        let mut h = History::default();
        h.add("manual note", Source::Manual, 100);
        h.add(&secret(), Source::Captured, 200);
        assert_eq!(save_history(&h, &path).unwrap(), 1);
        // Overwrite an existing store in place.
        h.add("second note", Source::Agent, 300);
        assert_eq!(save_history(&h, &path).unwrap(), 1);
        let report = load_history_with_report(&path).unwrap();
        assert_eq!(report.history.entries.len(), 2);
        assert_eq!(
            report
                .history
                .entries
                .iter()
                .find(|e| e.text == "second note")
                .unwrap()
                .source,
            Source::Agent
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "store is owner-only");
        }
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "no temp files left: {leftovers:?}");

        // One invalid-UTF-8 line does not lose the rest.
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(b"entry 50 500 0 0 manual \xff\xfe broken\n");
        bytes.extend_from_slice(b"entry 51 600 0 0 manual after broken\n");
        std::fs::write(&path, bytes).unwrap();
        let report = load_history_with_report(&path).unwrap();
        assert_eq!(report.skipped_total, 1);
        assert!(report
            .history
            .entries
            .iter()
            .any(|e| e.text == "after broken"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_store(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-clipboard-{name}-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("history.crabby")
    }

    #[test]
    fn backup_path_appends_instead_of_replacing_extension() {
        assert_eq!(
            backup_path(Path::new("/tmp/a/history.crabby")),
            Path::new("/tmp/a/history.crabby.bak")
        );
        assert_eq!(backup_path(Path::new("history")), Path::new("history.bak"));
        assert_eq!(
            backup_path(Path::new("my.history.v2")),
            Path::new("my.history.v2.bak")
        );
    }

    #[test]
    fn save_writes_identical_backup_without_sensitive_entries() {
        let path = temp_store("backup-save");
        let mut h = History::default();
        h.add("ordinary note", Source::Manual, 100);
        h.add(&secret(), Source::Captured, 200);
        assert_eq!(save_history(&h, &path).unwrap(), 1);
        let backup = backup_path(&path);
        let primary_text = std::fs::read_to_string(&path).unwrap();
        let backup_text = std::fs::read_to_string(&backup).unwrap();
        assert_eq!(primary_text, backup_text, "backup mirrors the save");
        assert!(
            !backup_text.contains("ghp_"),
            "secret must not reach the backup either"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&backup).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "backup is owner-only");
        }
        let report = load_history_with_report(&path).unwrap();
        assert!(!report.recovered_from_backup);
        assert_eq!(report.primary_error, None);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn fatally_corrupt_or_missing_primary_recovers_from_backup() {
        let path = temp_store("backup-recover");
        let mut h = History::default();
        h.add("kept note", Source::Manual, 100);
        h.add("https://example.com", Source::Captured, 200);
        save_history(&h, &path).unwrap();

        // Bad header: previously fatal, saving off all session.
        std::fs::write(&path, "not a store at all\n").unwrap();
        let report = load_history_with_report(&path).unwrap();
        assert!(report.recovered_from_backup);
        assert!(
            report
                .primary_error
                .as_deref()
                .unwrap_or("")
                .contains("bad header"),
            "primary failure is reported, without contents: {:?}",
            report.primary_error
        );
        assert_eq!(report.history.entries.len(), 2);
        // Loading never rewrites the corrupt primary.
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "not a store at all\n"
        );
        // The next save heals both files.
        save_history(&report.history, &path).unwrap();
        let healed = load_history_with_report(&path).unwrap();
        assert!(!healed.recovered_from_backup);
        assert_eq!(healed.history.entries.len(), 2);

        // Missing primary (deleted, disk hiccup): backup serves.
        std::fs::remove_file(&path).unwrap();
        let report = load_history_with_report(&path).unwrap();
        assert!(report.recovered_from_backup);
        assert_eq!(report.history.entries.len(), 2);

        // Oversized primary: rejected from metadata, backup serves.
        let big = std::fs::File::create(&path).unwrap();
        big.set_len(MAX_STORE_BYTES + 1).unwrap();
        drop(big);
        let report = load_history_with_report(&path).unwrap();
        assert!(report.recovered_from_backup);
        assert_eq!(report.history.entries.len(), 2);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn parseable_primary_wins_over_backup_and_both_bad_is_an_error() {
        let path = temp_store("backup-preference");
        let mut h = History::default();
        h.add("older backup note", Source::Manual, 100);
        save_history(&h, &path).unwrap();
        // Primary is newer and parses, with one corrupt line:
        // per-line recovery applies, the backup is not consulted.
        std::fs::write(
            &path,
            format!("{HEADER}\nentry 9 900 0 0 manual newer note\ngarbage\n"),
        )
        .unwrap();
        let report = load_history_with_report(&path).unwrap();
        assert!(!report.recovered_from_backup);
        assert_eq!(report.skipped_total, 1);
        assert_eq!(report.history.entries[0].text, "newer note");

        // Both unreadable: the primary's error is returned and
        // neither file is touched, so the GUI can disable
        // saving instead of overwriting the evidence.
        std::fs::write(&path, "primary junk\n").unwrap();
        std::fs::write(backup_path(&path), "backup junk\n").unwrap();
        let err = load_history_with_report(&path).unwrap_err();
        assert!(err.contains("bad header"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "primary junk\n");
        assert_eq!(
            std::fs::read_to_string(backup_path(&path)).unwrap(),
            "backup junk\n"
        );

        // Neither file exists: still an error, as before, so
        // callers can tell "no store yet" from an empty one.
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(backup_path(&path)).unwrap();
        assert!(load_history_with_report(&path).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn backup_failure_is_reported_but_primary_saved_and_clear_empties_both() {
        let path = temp_store("backup-failure");
        let mut h = History::default();
        h.add("first note", Source::Manual, 100);
        save_history(&h, &path).unwrap();

        // A directory where the backup belongs makes its
        // atomic rename fail.
        std::fs::remove_file(backup_path(&path)).unwrap();
        std::fs::create_dir(backup_path(&path)).unwrap();
        h.add("second note", Source::Manual, 200);
        let err = save_history(&h, &path).unwrap_err();
        assert!(err.contains("primary store"), "{err}");
        assert!(err.contains("recovery copy is stale"), "{err}");
        // The primary really did save the newer history.
        let report = load_history_with_report(&path).unwrap();
        assert!(!report.recovered_from_backup);
        assert_eq!(report.history.entries.len(), 2);

        // Once the obstruction is gone, saving an emptied
        // history empties the backup too: an in-app clear
        // cannot be resurrected from the recovery copy.
        std::fs::remove_dir(backup_path(&path)).unwrap();
        save_history(&History::default(), &path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let report = load_history_with_report(&path).unwrap();
        assert!(report.recovered_from_backup);
        assert!(report.history.entries.is_empty(), "clear emptied both");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn session_load_classifies_fresh_loaded_recovered_and_unreadable() {
        let path = temp_store("session-load");

        // Neither file exists: fresh, saving on.
        let load = load_history_for_session(&path);
        assert!(matches!(load, SessionLoad::Fresh), "{load:?}");
        assert!(load.saving_enabled());

        // Normal store: loaded from the primary.
        let mut h = History::default();
        h.add("session note", Source::Manual, 100);
        save_history(&h, &path).unwrap();
        match load_history_for_session(&path) {
            SessionLoad::Loaded(report) => {
                assert!(!report.recovered_from_backup);
                assert_eq!(report.history.entries.len(), 1);
            }
            other => panic!("expected Loaded, got {other:?}"),
        }

        // Missing primary, good backup: recovered, saving on.
        // (The agent host used to skip this case entirely
        // and start empty with saving on.)
        std::fs::remove_file(&path).unwrap();
        let load = load_history_for_session(&path);
        assert!(load.saving_enabled());
        match load {
            SessionLoad::Loaded(report) => {
                assert!(report.recovered_from_backup);
                assert_eq!(report.history.entries[0].text, "session note");
            }
            other => panic!("expected recovered Loaded, got {other:?}"),
        }

        // Missing primary, corrupt backup: unreadable,
        // saving off, backup left untouched. Treating this
        // as fresh would let the first save overwrite the
        // only remaining copy.
        std::fs::write(backup_path(&path), "backup junk\n").unwrap();
        let load = load_history_for_session(&path);
        assert!(!load.saving_enabled());
        match load {
            SessionLoad::Unreadable(e) => assert!(!e.is_empty()),
            other => panic!("expected Unreadable, got {other:?}"),
        }
        assert_eq!(
            std::fs::read_to_string(backup_path(&path)).unwrap(),
            "backup junk\n"
        );

        // Corrupt primary, no backup: unreadable, saving off.
        std::fs::remove_file(backup_path(&path)).unwrap();
        std::fs::write(&path, "primary junk\n").unwrap();
        let load = load_history_for_session(&path);
        assert!(matches!(load, SessionLoad::Unreadable(_)), "{load:?}");
        assert!(!load.saving_enabled());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "primary junk\n");

        // Both corrupt: unreadable, saving off.
        std::fs::write(backup_path(&path), "backup junk\n").unwrap();
        assert!(matches!(
            load_history_for_session(&path),
            SessionLoad::Unreadable(_)
        ));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn save_refuses_store_over_load_limit_and_writes_nothing() {
        let path = temp_store("oversized-save");
        std::fs::write(&path, "previous loadable store\n").unwrap();
        // Pinned entries are exempt from model caps, so
        // enough large pins serialise past MAX_STORE_BYTES;
        // writing that would produce a store the loader
        // refuses (and clobber the backup with it too).
        let mut h = History::default();
        let chunk = "x".repeat(crate::model::MAX_ENTRY_BYTES - 16);
        for i in 0..260u64 {
            h.insert_entry(Entry {
                id: i + 1,
                text: format!("{i:04}{chunk}"),
                kind: crate::model::EntryKind::Text,
                pinned: true,
                created_unix: i as i64,
                source: Source::Manual,
                sensitive: false,
                copy_count: 0,
            });
        }
        let (text, _) = serialize_history(&h);
        assert!(text.len() as u64 > MAX_STORE_BYTES);
        let err = save_history(&h, &path).unwrap_err();
        assert!(err.contains("nothing was written"), "{err}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "previous loadable store\n",
            "previous store untouched"
        );
        assert!(!backup_path(&path).exists(), "backup not clobbered");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
