//! Settings Leap-5 depth: change journal with undo/redo, diff
//! against a baseline, and redacted export.
//!
//! Settings modules validate and persist values; profiles and
//! bundles snapshot them. What was missing is the history in
//! between: what changed, when, from what to what, and how to
//! undo it. This journal records key/value transitions as
//! opaque strings (the owning settings module re-validates on
//! apply, so a crafted journal cannot smuggle an invalid value
//! past validation). Sensitive keys are redacted in export and
//! their values are never journaled at all: a change to a
//! sensitive key records only that it changed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const MAX_JOURNAL: usize = 1024;
pub const REDACTED: &str = "<redacted>";

fn clean_key(key: &str) -> Option<String> {
    let key = key.trim();
    let ok = (1..=128).contains(&key.len())
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    ok.then(|| key.to_string())
}
fn clean_value(v: &str) -> Option<String> {
    let ok = v.chars().count() <= 512 && !v.chars().any(|c| c.is_control());
    ok.then(|| v.to_string())
}
fn esc(s: &str) -> String {
    if s == "-" {
        return "%2D".into();
    }
    s.replace('%', "%25")
        .replace('\t', "%09")
        .replace('\n', "%0A")
        .replace('\r', "%0D")
}
fn unesc(s: &str) -> String {
    s.replace("%2D", "-")
        .replace("%09", "\t")
        .replace("%0A", "\n")
        .replace("%0D", "\r")
        .replace("%25", "%")
}

/// Keys whose values must never be journaled or exported.
/// Delegates to the settings-bundle list so journal, export and
/// import all redact exactly the same keys.
pub fn is_sensitive_key(key: &str) -> bool {
    crate::settings_bundle::is_sensitive_key(key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeSource {
    User,
    ProfileApply,
    Import,
    Undo,
    Redo,
    Reset,
}
impl ChangeSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeSource::User => "user",
            ChangeSource::ProfileApply => "profile",
            ChangeSource::Import => "import",
            ChangeSource::Undo => "undo",
            ChangeSource::Redo => "redo",
            ChangeSource::Reset => "reset",
        }
    }
    pub fn parse(s: &str) -> Option<ChangeSource> {
        match s {
            "user" => Some(ChangeSource::User),
            "profile" => Some(ChangeSource::ProfileApply),
            "import" => Some(ChangeSource::Import),
            "undo" => Some(ChangeSource::Undo),
            "redo" => Some(ChangeSource::Redo),
            "reset" => Some(ChangeSource::Reset),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeEntry {
    pub seq: u64,
    pub at_unix: i64,
    pub key: String,
    /// None = key was unset / removed, or value withheld
    /// (sensitive key; see `redacted`).
    pub old_value: Option<String>,
    pub new_value: Option<String>,
    pub source: ChangeSource,
    pub redacted: bool,
}

impl ChangeEntry {
    pub fn describe(&self) -> String {
        if self.redacted {
            return format!("{} changed (value hidden)", self.key);
        }
        match (&self.old_value, &self.new_value) {
            (Some(o), Some(n)) => format!("{}: {o} -> {n}", self.key),
            (None, Some(n)) => format!("{} set to {n}", self.key),
            (Some(o), None) => format!("{} cleared (was {o})", self.key),
            (None, None) => format!("{} touched", self.key),
        }
    }
}

/// One key's difference between two snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyDiff {
    pub key: String,
    pub baseline: Option<String>,
    pub current: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsJournal {
    entries: Vec<ChangeEntry>,
    /// Entries after this index are the redo tail.
    cursor: usize,
    next_seq: u64,
}

impl SettingsJournal {
    pub fn new() -> Self {
        SettingsJournal {
            entries: Vec::new(),
            cursor: 0,
            next_seq: 1,
        }
    }
    pub fn entries(&self) -> &[ChangeEntry] {
        &self.entries[..self.cursor]
    }
    pub fn len(&self) -> usize {
        self.cursor
    }
    pub fn is_empty(&self) -> bool {
        self.cursor == 0
    }
    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }
    pub fn can_redo(&self) -> bool {
        self.cursor < self.entries.len()
    }

    /// Record a change. No-op changes (old == new) and invalid
    /// keys/values are refused. Recording truncates the redo
    /// tail, like every editor. Sensitive values are dropped.
    pub fn record(
        &mut self,
        key: &str,
        old: Option<&str>,
        new: Option<&str>,
        source: ChangeSource,
        at_unix: i64,
    ) -> Result<u64, String> {
        let key = clean_key(key).ok_or("invalid settings key")?;
        let old = match old {
            None => None,
            Some(v) => Some(clean_value(v).ok_or("invalid old value")?),
        };
        let new = match new {
            None => None,
            Some(v) => Some(clean_value(v).ok_or("invalid new value")?),
        };
        if old == new {
            return Err("no change to record".into());
        }
        let redacted = is_sensitive_key(&key);
        self.entries.truncate(self.cursor);
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push(ChangeEntry {
            seq,
            at_unix,
            key,
            old_value: if redacted { None } else { old },
            new_value: if redacted { None } else { new },
            source,
            redacted,
        });
        self.cursor = self.entries.len();
        if self.entries.len() > MAX_JOURNAL {
            let excess = self.entries.len() - MAX_JOURNAL;
            self.entries.drain(..excess);
            self.cursor -= excess;
        }
        Ok(seq)
    }

    /// Undo the latest change: returns (key, value to restore).
    /// Redacted entries cannot be undone (the value was never
    /// stored) and are skipped over, reported as None for that
    /// step so the caller can say so honestly.
    pub fn undo(&mut self) -> Option<(String, Option<String>)> {
        while self.cursor > 0 {
            self.cursor -= 1;
            let e = &self.entries[self.cursor];
            if !e.redacted {
                return Some((e.key.clone(), e.old_value.clone()));
            }
        }
        None
    }

    pub fn redo(&mut self) -> Option<(String, Option<String>)> {
        while self.cursor < self.entries.len() {
            let e = self.entries[self.cursor].clone();
            self.cursor += 1;
            if !e.redacted {
                return Some((e.key, e.new_value));
            }
        }
        None
    }

    /// History for one key, newest first.
    pub fn history_for(&self, key: &str) -> Vec<&ChangeEntry> {
        self.entries()
            .iter()
            .rev()
            .filter(|e| e.key == key)
            .collect()
    }

    /// Changes since a timestamp (exclusive), oldest first, for
    /// a "what changed today" view.
    pub fn since(&self, after_unix: i64) -> Vec<&ChangeEntry> {
        self.entries()
            .iter()
            .filter(|e| e.at_unix > after_unix)
            .collect()
    }

    /// Keys changed most often, for surfacing frequently-tweaked
    /// settings. Ties break alphabetically.
    pub fn most_changed(&self, limit: usize) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for e in self.entries() {
            *counts.entry(e.key.as_str()).or_default() += 1;
        }
        let mut v: Vec<(String, usize)> = counts
            .into_iter()
            .map(|(k, c)| (k.to_string(), c))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.truncate(limit);
        v
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from("crabby-settings-journal\t1\n");
        for e in &self.entries {
            out.push_str(&format!(
                "entry\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                e.seq,
                e.at_unix,
                esc(&e.key),
                e.old_value
                    .as_deref()
                    .map(esc)
                    .unwrap_or_else(|| "-".into()),
                e.new_value
                    .as_deref()
                    .map(esc)
                    .unwrap_or_else(|| "-".into()),
                e.source.as_str(),
                e.redacted as u8,
            ));
        }
        out.push_str(&format!("cursor\t{}\n", self.cursor));
        out
    }

    pub fn from_text(text: &str) -> SettingsJournal {
        let mut j = SettingsJournal::new();
        let mut cursor = None;
        for line in text.lines().take(MAX_JOURNAL + 64) {
            let p: Vec<&str> = line.split('\t').collect();
            match p.as_slice() {
                ["entry", seq, at, key, old, new, source, redacted] => {
                    let parsed = (
                        seq.parse::<u64>(),
                        at.parse::<i64>(),
                        clean_key(&unesc(key)),
                        ChangeSource::parse(source),
                    );
                    if let (Ok(seq), Ok(at), Some(key), Some(source)) = parsed {
                        let redacted = *redacted == "1" || is_sensitive_key(&key);
                        let val = |v: &str| -> Option<String> {
                            if redacted || v == "-" {
                                None
                            } else {
                                clean_value(&unesc(v))
                            }
                        };
                        if j.entries.len() < MAX_JOURNAL {
                            j.next_seq = j.next_seq.max(seq.saturating_add(1));
                            j.entries.push(ChangeEntry {
                                seq,
                                at_unix: at,
                                key,
                                old_value: val(old),
                                new_value: val(new),
                                source,
                                redacted,
                            });
                        }
                    }
                }
                ["cursor", v] => cursor = v.parse::<usize>().ok(),
                _ => {}
            }
        }
        j.cursor = cursor.unwrap_or(j.entries.len()).min(j.entries.len());
        j
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        use std::io::Write;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        // Unique create_new temp + rename, owner-only on Unix:
        // a predictable temp name would let a pre-planted
        // symlink redirect the truncate onto another file, and
        // the journal names every changed key.
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = path.with_extension(format!("txt.tmp-{}-{nonce}", std::process::id()));
        let write_tmp = |tmp: &Path| -> std::io::Result<()> {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(tmp)?;
            f.write_all(self.to_text().as_bytes())?;
            f.sync_all()
        };
        if let Err(e) = write_tmp(&tmp) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        match std::fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }
    pub fn load_from(path: &Path) -> SettingsJournal {
        // Bounded: MAX_JOURNAL entries of capped fields fit in
        // ~1 MiB; a planted oversized file is refused whole
        // rather than slurped.
        use std::io::Read;
        const MAX_JOURNAL_BYTES: u64 = 2 * 1024 * 1024;
        let Ok(mut f) = std::fs::File::open(path) else {
            return SettingsJournal::default();
        };
        let mut buf = Vec::new();
        if f.by_ref()
            .take(MAX_JOURNAL_BYTES + 1)
            .read_to_end(&mut buf)
            .is_err()
            || buf.len() as u64 > MAX_JOURNAL_BYTES
        {
            return SettingsJournal::default();
        }
        String::from_utf8(buf)
            .map(|t| SettingsJournal::from_text(&t))
            .unwrap_or_default()
    }
}

pub fn journal_path(data_dir: &Path) -> PathBuf {
    data_dir.join("settings-journal.txt")
}

/// Diff two snapshots (baseline vs current), sorted by key.
/// Sensitive keys report presence only, never values.
pub fn diff_snapshots(
    baseline: &BTreeMap<String, String>,
    current: &BTreeMap<String, String>,
) -> Vec<KeyDiff> {
    let keys: std::collections::BTreeSet<&String> = baseline.keys().chain(current.keys()).collect();
    keys.into_iter()
        .filter_map(|k| {
            let (b, c) = (baseline.get(k), current.get(k));
            if b == c {
                return None;
            }
            let redacted = is_sensitive_key(k);
            Some(KeyDiff {
                key: k.clone(),
                baseline: if redacted {
                    b.map(|_| REDACTED.to_string())
                } else {
                    b.cloned()
                },
                current: if redacted {
                    c.map(|_| REDACTED.to_string())
                } else {
                    c.cloned()
                },
            })
        })
        .collect()
}

/// Export a snapshot as `key=value` lines for sharing/support,
/// with sensitive values redacted. Keys are validated; anything
/// malformed is dropped rather than exported raw.
pub fn export_redacted(snapshot: &BTreeMap<String, String>) -> String {
    let mut out = String::from("# CrabbyFiles settings export (sensitive values redacted)\n");
    for (k, v) in snapshot {
        if clean_key(k).is_none() || clean_value(v).is_none() {
            continue;
        }
        if is_sensitive_key(k) {
            out.push_str(&format!("{k}={REDACTED}\n"));
        } else {
            out.push_str(&format!("{k}={v}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_undo_redo_and_tail_truncation() {
        let mut j = SettingsJournal::new();
        j.record("theme", Some("light"), Some("dark"), ChangeSource::User, 10)
            .unwrap();
        j.record("theme", Some("dark"), Some("glass"), ChangeSource::User, 20)
            .unwrap();
        assert!(j
            .record(
                "theme",
                Some("glass"),
                Some("glass"),
                ChangeSource::User,
                21
            )
            .is_err());
        assert!(j
            .record("bad key!", None, Some("x"), ChangeSource::User, 21)
            .is_err());
        assert_eq!(j.undo(), Some(("theme".into(), Some("dark".into()))));
        assert!(j.can_redo());
        assert_eq!(j.redo(), Some(("theme".into(), Some("glass".into()))));
        j.undo();
        // New change truncates the redo tail.
        j.record("accent", None, Some("blue"), ChangeSource::User, 30)
            .unwrap();
        assert!(!j.can_redo());
        assert_eq!(j.len(), 2);
        assert_eq!(j.history_for("theme").len(), 1);
    }

    #[test]
    fn sensitive_values_never_stored_or_exported() {
        let mut j = SettingsJournal::new();
        j.record(
            "account.password",
            Some("hunter2"),
            Some("correct horse"),
            ChangeSource::User,
            1,
        )
        .unwrap();
        let text = j.to_text();
        assert!(!text.contains("hunter2") && !text.contains("correct horse"));
        assert_eq!(
            j.entries()[0].describe(),
            "account.password changed (value hidden)"
        );
        assert_eq!(j.undo(), None, "redacted change cannot be undone");
        let snap: BTreeMap<String, String> = [
            ("theme".into(), "dark".into()),
            ("sync.token".into(), "abc123".into()),
        ]
        .into_iter()
        .collect();
        let export = export_redacted(&snap);
        assert!(export.contains("theme=dark"));
        assert!(!export.contains("abc123"));
        assert!(export.contains(REDACTED));
    }

    #[test]
    fn diff_and_most_changed_and_since() {
        let base: BTreeMap<String, String> = [("a".into(), "1".into()), ("b".into(), "2".into())]
            .into_iter()
            .collect();
        let cur: BTreeMap<String, String> = [("a".into(), "9".into()), ("c".into(), "3".into())]
            .into_iter()
            .collect();
        let diff = diff_snapshots(&base, &cur);
        assert_eq!(diff.len(), 3);
        assert_eq!(diff[0].key, "a");
        assert_eq!(diff[1].current, None);
        let mut j = SettingsJournal::new();
        for t in 0..3 {
            j.record("theme", Some("a"), Some("b"), ChangeSource::User, t)
                .unwrap();
        }
        j.record("accent", None, Some("red"), ChangeSource::User, 99)
            .unwrap();
        assert_eq!(j.most_changed(1), vec![("theme".to_string(), 3)]);
        assert_eq!(j.since(2).len(), 1);
    }

    #[test]
    fn persistence_roundtrip_with_cursor_and_corrupt() {
        let mut j = SettingsJournal::new();
        j.record(
            "theme",
            Some("light"),
            Some("dark"),
            ChangeSource::ProfileApply,
            5,
        )
        .unwrap();
        j.record("volume", Some("50"), None, ChangeSource::Reset, 6)
            .unwrap();
        j.undo();
        let back = SettingsJournal::from_text(&j.to_text());
        assert_eq!(back, j);
        assert!(back.can_redo());
        // Corrupt lines skipped; a sensitive key smuggled with a
        // value in the file is re-redacted on load.
        let corrupt = "entry\t1\t5\taccount.pin\t1234\t5678\tuser\t0\ngarbage\ncursor\t99\n";
        let loaded = SettingsJournal::from_text(corrupt);
        assert_eq!(loaded.len(), 1);
        assert!(loaded.entries()[0].redacted);
        assert_eq!(loaded.entries()[0].old_value, None);
    }
}
