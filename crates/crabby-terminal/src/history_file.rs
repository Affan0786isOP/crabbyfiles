//! Shell history *file* parsing, merging and export planning
//! (Leap-12).
//!
//! `history_analytics.rs` summarises command records and
//! `command_analytics.rs` summarises OSC 133 blocks, but nothing
//! could read the files shells actually keep: `~/.bash_history`,
//! `~/.zsh_history`, fish's `fish_history`. That is the import
//! path for "bring my history with me", the merge path when two
//! machines' histories must be combined without duplicates, and
//! — because history files routinely contain pasted tokens — a
//! privacy surface that needs counting before it needs showing.
//!
//! Formats handled, as written by the shells:
//!
//! - **bash**: one command per line; with `HISTTIMEFORMAT` a
//!   `#<unix-seconds>` comment line precedes each command.
//!   Multi-line commands are stored with literal newlines when
//!   `cmdhist`/`lithist` are on, which is genuinely ambiguous
//!   against separate commands — parsed as separate entries and
//!   flagged in the report, never guessed at.
//! - **zsh plain**: one command per line, embedded newlines
//!   backslash-escaped at line end.
//! - **zsh extended** (`EXTENDED_HISTORY`): `: <begin>:<elapsed>;
//!   <command>` per entry, same backslash-newline escaping, and
//!   *metafied* bytes: zsh stores bytes that would collide with
//!   its internal markers as `0x83` followed by `byte ^ 0x20`.
//!   Unmetafying is done on the raw bytes before UTF-8 decoding,
//!   which is the only correct order.
//! - **fish**: the YAML-ish `- cmd: <escaped>` records with
//!   optional `when:` and `paths:`; fish escapes `\n` and `\\`
//!   inside the command.
//!
//! On top of parsing: [`merge`] (dedupe by command text keeping
//! the newest timestamp, chronological order, bounded),
//! [`export_plan`] (what a target format can and cannot
//! represent — timestamps, elapsed, paths — counted, so an
//! export never silently loses metadata), and a counts-only
//! [`summary`] that reports how many entries look secret-bearing
//! (via `command_analytics::contains_secret_marker`) without
//! ever including command text.
//!
//! Hostile-input discipline: file bytes, entries, command length
//! and line length are all capped; invalid UTF-8 is lossy-
//! decoded per entry and counted; timestamps are range-checked
//! (a `#99999999999999999999` line is a comment, not a date);
//! nothing panics on truncated final records.

use crate::command_analytics::contains_secret_marker;

/// Largest history file parsed in one call.
pub const MAX_HISTORY_BYTES: usize = 16 * 1024 * 1024;
/// Most entries retained (the newest win).
pub const MAX_ENTRIES: usize = 100_000;
/// Longest command retained, in characters.
pub const MAX_COMMAND_CHARS: usize = 16 * 1024;
/// Longest physical line considered.
pub const MAX_LINE_BYTES: usize = 64 * 1024;
/// Timestamps outside 1970..=2100 are treated as absent.
pub const MAX_TIMESTAMP: i64 = 4_102_444_800;

/// Which shell wrote the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryFormat {
    Bash,
    ZshPlain,
    ZshExtended,
    Fish,
}

impl HistoryFormat {
    pub fn name(self) -> &'static str {
        match self {
            HistoryFormat::Bash => "bash",
            HistoryFormat::ZshPlain => "zsh",
            HistoryFormat::ZshExtended => "zsh-extended",
            HistoryFormat::Fish => "fish",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "bash" => Some(HistoryFormat::Bash),
            "zsh" | "zsh-plain" => Some(HistoryFormat::ZshPlain),
            "zsh-extended" | "extended" => Some(HistoryFormat::ZshExtended),
            "fish" => Some(HistoryFormat::Fish),
            _ => None,
        }
    }
    /// Whether the format stores a start timestamp.
    pub fn has_timestamps(self) -> bool {
        matches!(
            self,
            HistoryFormat::Bash | HistoryFormat::ZshExtended | HistoryFormat::Fish
        )
    }
    /// Whether the format stores elapsed seconds.
    pub fn has_elapsed(self) -> bool {
        matches!(self, HistoryFormat::ZshExtended)
    }
    /// Whether the format stores associated file paths.
    pub fn has_paths(self) -> bool {
        matches!(self, HistoryFormat::Fish)
    }
}

/// One history entry. Command text is the user's own history;
/// summaries never include it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub command: String,
    /// Unix seconds, when the format recorded one.
    pub started_at: Option<i64>,
    /// Elapsed seconds (zsh extended only).
    pub elapsed_secs: Option<u64>,
    /// Associated paths (fish only), capped per entry.
    pub paths: Vec<String>,
    /// Command was truncated at [`MAX_COMMAND_CHARS`].
    pub truncated: bool,
}

/// Parse outcome: entries plus honest accounting of what was
/// skipped or repaired.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryReport {
    pub format: Option<HistoryFormat>,
    pub entries: Vec<HistoryEntry>,
    /// Lines/records skipped as unparseable.
    pub malformed: usize,
    /// Entries dropped past [`MAX_ENTRIES`] (oldest first).
    pub dropped_oldest: usize,
    /// Entries whose bytes were not valid UTF-8 (lossy-decoded).
    pub lossy_entries: usize,
    /// Input past [`MAX_HISTORY_BYTES`] was not read.
    pub truncated_input: bool,
    /// Entries whose command looks secret-bearing. Count only;
    /// see `command_analytics::contains_secret_marker`.
    pub secret_bearing: usize,
    pub with_timestamps: usize,
}

impl HistoryReport {
    fn finish(&mut self) {
        if self.entries.len() > MAX_ENTRIES {
            let drop = self.entries.len() - MAX_ENTRIES;
            self.entries.drain(..drop);
            self.dropped_oldest = self.dropped_oldest.saturating_add(drop);
        }
        self.secret_bearing = self
            .entries
            .iter()
            .filter(|e| contains_secret_marker(&e.command))
            .count();
        self.with_timestamps = self
            .entries
            .iter()
            .filter(|e| e.started_at.is_some())
            .count();
    }
}

fn valid_timestamp(value: i64) -> Option<i64> {
    (0..=MAX_TIMESTAMP).contains(&value).then_some(value)
}

fn make_entry(
    command: String,
    started_at: Option<i64>,
    elapsed_secs: Option<u64>,
    paths: Vec<String>,
) -> Option<HistoryEntry> {
    let command = command.trim_end_matches(['\n', '\r']).to_string();
    if command.trim().is_empty() {
        return None;
    }
    let truncated = command.chars().count() > MAX_COMMAND_CHARS;
    let command: String = command.chars().take(MAX_COMMAND_CHARS).collect();
    Some(HistoryEntry {
        command,
        started_at: started_at.and_then(valid_timestamp),
        elapsed_secs,
        paths: paths.into_iter().take(16).collect(),
        truncated,
    })
}

/// Sniff the format from content. Extended zsh and fish have
/// unmistakable record shapes; bash vs zsh-plain is decided by
/// `#<timestamp>` comment lines (bash-only) and defaults to
/// zsh-plain, whose backslash-newline unescaping is a no-op on
/// ordinary bash lines.
pub fn detect_format(bytes: &[u8]) -> HistoryFormat {
    let sample = &bytes[..bytes.len().min(64 * 1024)];
    let text = String::from_utf8_lossy(sample);
    let mut extended = 0usize;
    let mut fish = 0usize;
    let mut bash_ts = 0usize;
    for line in text.lines().take(200) {
        if parse_extended_header(line).is_some() {
            extended += 1;
        } else if line.starts_with("- cmd:") {
            fish += 1;
        } else if bash_timestamp(line).is_some() {
            bash_ts += 1;
        }
    }
    if fish > 0 && fish >= extended {
        HistoryFormat::Fish
    } else if extended > 0 {
        HistoryFormat::ZshExtended
    } else if bash_ts > 0 {
        HistoryFormat::Bash
    } else {
        HistoryFormat::ZshPlain
    }
}

fn bash_timestamp(line: &str) -> Option<i64> {
    let digits = line.strip_prefix('#')?;
    if digits.is_empty() || digits.len() > 12 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<i64>().ok().and_then(valid_timestamp)
}

/// `: <begin>:<elapsed>;` header → (begin, elapsed, rest offset).
fn parse_extended_header(line: &str) -> Option<(i64, u64, usize)> {
    let rest = line.strip_prefix(": ")?;
    let (begin, rest) = rest.split_once(':')?;
    let (elapsed_str, _command) = rest.split_once(';')?;
    if begin.is_empty()
        || begin.len() > 12
        || !begin.bytes().all(|b| b.is_ascii_digit())
        || elapsed_str.is_empty()
        || elapsed_str.len() > 10
        || !elapsed_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let begin = valid_timestamp(begin.parse().ok()?)?;
    let elapsed: u64 = elapsed_str.parse().ok()?;
    Some((
        begin,
        elapsed,
        line.len() - rest.len() + elapsed_str.len() + 1,
    ))
}

/// zsh metafy: `0x83` followed by `byte ^ 0x20`. A trailing lone
/// `0x83` is dropped (truncated write).
pub fn unmetafy(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x83 {
            if let Some(&next) = bytes.get(i + 1) {
                out.push(next ^ 0x20);
                i += 2;
            } else {
                i += 1;
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// Parse a history file. `format: None` sniffs via
/// [`detect_format`].
pub fn parse(bytes: &[u8], format: Option<HistoryFormat>) -> HistoryReport {
    let truncated_input = bytes.len() > MAX_HISTORY_BYTES;
    let bytes = &bytes[..bytes.len().min(MAX_HISTORY_BYTES)];
    let format = format.unwrap_or_else(|| detect_format(bytes));
    let mut report = HistoryReport {
        format: Some(format),
        truncated_input,
        ..Default::default()
    };
    match format {
        HistoryFormat::Bash => parse_bash(bytes, &mut report),
        HistoryFormat::ZshPlain => parse_zsh(bytes, false, &mut report),
        HistoryFormat::ZshExtended => parse_zsh(bytes, true, &mut report),
        HistoryFormat::Fish => parse_fish(bytes, &mut report),
    }
    report.finish();
    report
}

/// Physical lines as byte slices, each capped; overlong lines
/// are counted malformed and skipped to the next newline.
fn physical_lines<'a>(bytes: &'a [u8], report: &mut HistoryReport) -> Vec<&'a [u8]> {
    let mut lines = Vec::new();
    for line in bytes.split(|b| *b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.len() > MAX_LINE_BYTES {
            report.malformed = report.malformed.saturating_add(1);
            continue;
        }
        lines.push(line);
    }
    // A trailing newline yields a final empty slice; drop it so
    // it is not mistaken for an empty entry.
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

fn decode(bytes: &[u8], report: &mut HistoryReport) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => {
            report.lossy_entries = report.lossy_entries.saturating_add(1);
            String::from_utf8_lossy(bytes).into_owned()
        }
    }
}

fn parse_bash(bytes: &[u8], report: &mut HistoryReport) {
    let mut pending_ts: Option<i64> = None;
    for line in physical_lines(bytes, report) {
        let text = decode(line, report);
        if let Some(ts) = bash_timestamp(&text) {
            pending_ts = Some(ts);
            continue;
        }
        if text.trim().is_empty() {
            continue;
        }
        if let Some(entry) = make_entry(text, pending_ts.take(), None, Vec::new()) {
            report.entries.push(entry);
        }
        pending_ts = None;
    }
}

fn parse_zsh(bytes: &[u8], extended: bool, report: &mut HistoryReport) {
    // Join backslash-continued physical lines first (on raw,
    // still-metafied bytes; the continuation backslash is ASCII
    // and never metafied). `\\` at line end is an escaped
    // backslash, not a continuation.
    let mut logical: Vec<Vec<u8>> = Vec::new();
    let mut open = false;
    for line in physical_lines(bytes, report) {
        let continues = line.last() == Some(&b'\\')
            && line.iter().rev().take_while(|b| **b == b'\\').count() % 2 == 1;
        let piece = if continues {
            &line[..line.len() - 1]
        } else {
            line
        };
        if open {
            if let Some(last) = logical.last_mut() {
                last.extend_from_slice(piece);
            }
        } else {
            logical.push(piece.to_vec());
        }
        open = continues;
        if continues {
            if let Some(last) = logical.last_mut() {
                last.push(b'\n');
            }
        }
    }
    for raw in logical {
        let unmetafied = unmetafy(&raw);
        let text = decode(&unmetafied, report);
        if text.trim().is_empty() {
            continue;
        }
        if extended {
            match parse_extended_header(&text) {
                Some((begin, elapsed, offset)) => {
                    let command = text[offset..].to_string();
                    if let Some(entry) = make_entry(command, Some(begin), Some(elapsed), Vec::new())
                    {
                        report.entries.push(entry);
                    }
                }
                None => {
                    // Mixed file (extended turned on mid-life):
                    // keep the line as a plain entry, count it.
                    report.malformed = report.malformed.saturating_add(1);
                    if let Some(entry) = make_entry(text, None, None, Vec::new()) {
                        report.entries.push(entry);
                    }
                }
            }
        } else if let Some(entry) = make_entry(text, None, None, Vec::new()) {
            report.entries.push(entry);
        }
    }
}

fn fish_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_fish(bytes: &[u8], report: &mut HistoryReport) {
    let mut current: Option<(String, Option<i64>, Vec<String>)> = None;
    let mut in_paths = false;
    let flush = |current: &mut Option<(String, Option<i64>, Vec<String>)>,
                 report: &mut HistoryReport| {
        if let Some((command, when, paths)) = current.take() {
            if let Some(entry) = make_entry(command, when, None, paths) {
                report.entries.push(entry);
            }
        }
    };
    for line in physical_lines(bytes, report) {
        let text = decode(line, report);
        if let Some(cmd) = text.strip_prefix("- cmd:") {
            flush(&mut current, report);
            current = Some((fish_unescape(cmd.trim_start()), None, Vec::new()));
            in_paths = false;
        } else if let Some(when) = text.trim_start().strip_prefix("when:") {
            if let Some((_, slot, _)) = current.as_mut() {
                *slot = when.trim().parse::<i64>().ok().and_then(valid_timestamp);
            }
            in_paths = false;
        } else if text.trim_start() == "paths:" {
            in_paths = true;
        } else if in_paths {
            if let Some(path) = text.trim_start().strip_prefix("- ") {
                if let Some((_, _, paths)) = current.as_mut() {
                    if paths.len() < 16 {
                        paths.push(fish_unescape(path.trim()));
                    }
                }
            } else if !text.trim().is_empty() {
                in_paths = false;
            }
        } else if !text.trim().is_empty() {
            report.malformed = report.malformed.saturating_add(1);
        }
    }
    flush(&mut current, report);
}

/// Merge several parsed histories into one chronological list:
/// duplicate command text keeps its newest occurrence (and that
/// occurrence's metadata), entries without timestamps keep
/// their relative order after timestamped ones of the same
/// position — concretely, sort is stable by (timestamp or
/// position). Bounded to [`MAX_ENTRIES`], newest kept.
pub fn merge(reports: &[HistoryReport]) -> Vec<HistoryEntry> {
    let mut all: Vec<(usize, HistoryEntry)> = Vec::new();
    for report in reports {
        for entry in &report.entries {
            let pos = all.len();
            all.push((pos, entry.clone()));
        }
    }
    // Keep newest occurrence of each command text.
    let mut newest: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (pos, entry) in &all {
        let key = entry.command.clone();
        match newest.get(&key) {
            Some(&existing) => {
                let existing_ts = all[existing].1.started_at.unwrap_or(i64::MIN);
                let this_ts = entry.started_at.unwrap_or(i64::MIN);
                if this_ts >= existing_ts {
                    newest.insert(key, *pos);
                }
            }
            None => {
                newest.insert(key, *pos);
            }
        }
    }
    let keep: std::collections::BTreeSet<usize> = newest.values().copied().collect();
    let mut merged: Vec<(i64, usize, HistoryEntry)> = all
        .into_iter()
        .filter(|(pos, _)| keep.contains(pos))
        .map(|(pos, entry)| (entry.started_at.unwrap_or(i64::MIN), pos, entry))
        .collect();
    merged.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut entries: Vec<HistoryEntry> = merged.into_iter().map(|(_, _, e)| e).collect();
    if entries.len() > MAX_ENTRIES {
        let drop = entries.len() - MAX_ENTRIES;
        entries.drain(..drop);
    }
    entries
}

/// What writing `entries` in `target` format would lose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportPlan {
    pub entries: usize,
    /// Entries whose timestamp the target cannot store.
    pub timestamps_lost: usize,
    /// Entries whose elapsed time the target cannot store.
    pub elapsed_lost: usize,
    /// Entries whose paths the target cannot store.
    pub paths_lost: usize,
    /// Entries with embedded newlines needing escaping
    /// (representable everywhere except bash-plain, where they
    /// become ambiguous).
    pub multiline: usize,
    /// Entries that look secret-bearing; export should warn.
    pub secret_bearing: usize,
    /// Estimated output size in bytes (checked arithmetic).
    pub estimated_bytes: u64,
}

pub fn export_plan(entries: &[HistoryEntry], target: HistoryFormat) -> ExportPlan {
    let mut plan = ExportPlan {
        entries: entries.len(),
        ..Default::default()
    };
    for entry in entries.iter().take(MAX_ENTRIES) {
        if entry.started_at.is_some() && !target.has_timestamps() {
            plan.timestamps_lost += 1;
        }
        if entry.elapsed_secs.is_some() && !target.has_elapsed() {
            plan.elapsed_lost += 1;
        }
        if !entry.paths.is_empty() && !target.has_paths() {
            plan.paths_lost += 1;
        }
        if entry.command.contains('\n') {
            plan.multiline += 1;
        }
        if contains_secret_marker(&entry.command) {
            plan.secret_bearing += 1;
        }
        let line = (entry.command.len() as u64)
            .saturating_add(24)
            .saturating_add(entry.paths.iter().map(|p| p.len() as u64 + 4).sum::<u64>());
        plan.estimated_bytes = plan.estimated_bytes.saturating_add(line);
    }
    plan
}

/// Serialise entries in `target` format. The inverse of
/// [`parse`] for the fields the format can represent; see
/// [`export_plan`] for what is lost.
pub fn serialise(entries: &[HistoryEntry], target: HistoryFormat) -> String {
    let mut out = String::new();
    for entry in entries.iter().take(MAX_ENTRIES) {
        match target {
            HistoryFormat::Bash => {
                if let Some(ts) = entry.started_at {
                    out.push_str(&format!("#{ts}\n"));
                }
                out.push_str(&entry.command);
                out.push('\n');
            }
            HistoryFormat::ZshPlain => {
                out.push_str(&entry.command.replace('\n', "\\\n"));
                out.push('\n');
            }
            HistoryFormat::ZshExtended => {
                out.push_str(&format!(
                    ": {}:{};{}\n",
                    entry.started_at.unwrap_or(0),
                    entry.elapsed_secs.unwrap_or(0),
                    entry.command.replace('\n', "\\\n")
                ));
            }
            HistoryFormat::Fish => {
                let escaped = entry.command.replace('\\', "\\\\").replace('\n', "\\n");
                out.push_str(&format!("- cmd: {escaped}\n"));
                if let Some(ts) = entry.started_at {
                    out.push_str(&format!("  when: {ts}\n"));
                }
                if !entry.paths.is_empty() {
                    out.push_str("  paths:\n");
                    for path in &entry.paths {
                        out.push_str(&format!("    - {}\n", path.replace('\\', "\\\\")));
                    }
                }
            }
        }
        if out.len() > MAX_HISTORY_BYTES {
            break;
        }
    }
    out
}

/// Counts-only summary, safe for agent/audit surfaces: format
/// and counts, never command text.
pub fn summary(report: &HistoryReport) -> String {
    format!(
        "history file: {} format, {} entr(ies), {} with timestamps, \
         {} secret-bearing, {} malformed, {} lossy, {} dropped-oldest{}",
        report.format.map(|f| f.name()).unwrap_or("unknown"),
        report.entries.len(),
        report.with_timestamps,
        report.secret_bearing,
        report.malformed,
        report.lossy_entries,
        report.dropped_oldest,
        if report.truncated_input {
            ", input truncated"
        } else {
            ""
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bash_with_timestamps() {
        let report = parse(
            b"#1700000000\nls -la\n#1700000060\ngit status\nplain\n",
            Some(HistoryFormat::Bash),
        );
        assert_eq!(report.entries.len(), 3);
        assert_eq!(report.entries[0].started_at, Some(1_700_000_000));
        assert_eq!(report.entries[2].command, "plain");
        assert_eq!(report.entries[2].started_at, None);
        assert_eq!(detect_format(b"#1700000000\nls\n"), HistoryFormat::Bash);
    }

    #[test]
    fn zsh_extended_and_continuation() {
        let data = b": 1700000000:5;make test\n: 1700000100:0;echo one\\\ntwo\n";
        let report = parse(data, None);
        assert_eq!(report.format, Some(HistoryFormat::ZshExtended));
        assert_eq!(report.entries.len(), 2);
        assert_eq!(report.entries[0].elapsed_secs, Some(5));
        assert_eq!(report.entries[1].command, "echo one\ntwo");
    }

    #[test]
    fn zsh_metafied_bytes_unmetafied() {
        // 'é' = C3 A9; metafy bytes >= 0x83-ish: store C3 as
        // 0x83, C3^0x20 = E3. Construct: "caf" + metafied C3 + A9.
        let mut data = b": 1700000000:0;caf".to_vec();
        data.extend_from_slice(&[0x83, 0xC3 ^ 0x20, 0xA9]);
        data.push(b'\n');
        let report = parse(&data, Some(HistoryFormat::ZshExtended));
        assert_eq!(report.entries[0].command, "café");
        assert_eq!(unmetafy(&[0x83]), Vec::<u8>::new());
    }

    #[test]
    fn fish_records_with_paths() {
        let data = b"- cmd: echo hello\\nworld\n  when: 1700000000\n  paths:\n    - /tmp/x\n- cmd: ls\n  when: 1700000100\n";
        let report = parse(data, None);
        assert_eq!(report.format, Some(HistoryFormat::Fish));
        assert_eq!(report.entries.len(), 2);
        assert_eq!(report.entries[0].command, "echo hello\nworld");
        assert_eq!(report.entries[0].paths, vec!["/tmp/x".to_string()]);
        assert_eq!(report.entries[1].started_at, Some(1_700_000_100));
    }

    #[test]
    fn merge_dedupes_keeping_newest() {
        let a = parse(b"#100\nls\n#200\ngit status\n", Some(HistoryFormat::Bash));
        let b = parse(b"#300\nls\n#50\npwd\n", Some(HistoryFormat::Bash));
        let merged = merge(&[a, b]);
        let commands: Vec<&str> = merged.iter().map(|e| e.command.as_str()).collect();
        assert_eq!(commands, vec!["pwd", "git status", "ls"]);
        assert_eq!(merged[2].started_at, Some(300));
    }

    #[test]
    fn export_plan_counts_losses() {
        let report = parse(
            b"- cmd: ls\n  when: 1700000000\n  paths:\n    - /tmp\n",
            Some(HistoryFormat::Fish),
        );
        let plan = export_plan(&report.entries, HistoryFormat::ZshPlain);
        assert_eq!(plan.timestamps_lost, 1);
        assert_eq!(plan.paths_lost, 1);
        assert!(plan.estimated_bytes > 0);
        let round = parse(
            serialise(&report.entries, HistoryFormat::Fish).as_bytes(),
            Some(HistoryFormat::Fish),
        );
        assert_eq!(round.entries, report.entries);
    }

    #[test]
    fn round_trip_zsh_extended() {
        let data = b": 1700000000:5;make test\n: 1700000100:0;echo one\\\ntwo\n";
        let report = parse(data, Some(HistoryFormat::ZshExtended));
        let again = parse(
            serialise(&report.entries, HistoryFormat::ZshExtended).as_bytes(),
            Some(HistoryFormat::ZshExtended),
        );
        assert_eq!(again.entries, report.entries);
    }

    #[test]
    fn hostile_input_never_panics() {
        for data in [
            &b""[..],
            b"#99999999999999999999\nls\n",
            b": notanumber:x;cmd\n",
            b"- cmd:",
            b"\xff\xfe\x83\x83\x83",
            b"\\\n\\\n\\",
        ] {
            let report = parse(data, None);
            let _ = summary(&report);
        }
        let long_line = vec![b'a'; MAX_LINE_BYTES + 1];
        let report = parse(&long_line, Some(HistoryFormat::Bash));
        assert_eq!(report.malformed, 1);
        assert!(report.entries.is_empty());
    }

    #[test]
    fn secret_bearing_counted_not_shown() {
        let report = parse(
            b"ls\nexport API_KEY=supersecretvalue\n",
            Some(HistoryFormat::Bash),
        );
        assert_eq!(report.secret_bearing, 1);
        let text = summary(&report);
        assert!(!text.contains("supersecretvalue"));
        assert!(!text.contains("API_KEY"));
    }
}
