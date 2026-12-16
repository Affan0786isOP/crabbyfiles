//! History persistence: strict line-oriented store with atomic
//! save. Sensitive entries are **never written** (privacy
//! default, labelled in the UI). The file is plain text with
//! backslash-escaped entry bodies; point `--store` somewhere
//! private.
//!
//! Format (v1):
//! ```text
//! crabby-clipboard-history 1
//! entry <id> <created_unix> <pinned 0|1> <copy_count> <escaped text>
//! ```
//! Escapes: `\\`, `\n`, `\r`, `\t`. Kind/sensitivity are
//! recomputed on load rather than trusted from disk.

use std::path::Path;

use crate::model::{classify, looks_sensitive, Entry, History, Source};

pub const HEADER: &str = "crabby-clipboard-history 1";

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

fn unescape(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                other => return Err(format!("bad escape \\{}", other.unwrap_or(' '))),
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

/// Serialise, skipping sensitive entries. Returns the text and
/// how many sensitive entries were withheld.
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
            "entry {} {} {} {} {}\n",
            e.id,
            e.created_unix,
            if e.pinned { 1 } else { 0 },
            e.copy_count,
            escape(&e.text)
        ));
    }
    (out, withheld)
}

pub fn deserialize_history(text: &str) -> Result<History, String> {
    let mut lines = text.lines();
    match lines.next() {
        Some(h) if h.trim() == HEADER => {}
        _ => return Err("not a crabby-clipboard history file (bad header)".into()),
    }
    let mut history = History::default();
    for (n, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let bad = |what: &str| format!("line {}: bad {what}", n + 2);
        let mut parts = line.splitn(6, ' ');
        if parts.next() != Some("entry") {
            return Err(bad("record"));
        }
        let id: u64 = parts
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| bad("id"))?;
        let created: i64 = parts
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| bad("timestamp"))?;
        let pinned = match parts.next() {
            Some("1") => true,
            Some("0") => false,
            _ => return Err(bad("pinned flag")),
        };
        let copy_count: u32 = parts
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| bad("copy count"))?;
        let body = parts.next().ok_or_else(|| bad("text"))?;
        let text = unescape(body).map_err(|e| format!("line {}: {e}", n + 2))?;
        history.insert_entry(Entry {
            id,
            kind: classify(&text),
            sensitive: looks_sensitive(&text),
            text,
            pinned,
            created_unix: created,
            source: Source::Captured,
            copy_count,
        });
    }
    Ok(history)
}

pub fn save_history(history: &History, path: &Path) -> Result<usize, String> {
    let (text, withheld) = serialize_history(history);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    // The store is plain text: owner-only on Unix, set before
    // the rename so the visible file is never world-readable.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot rename to {}: {e}", path.display()))?;
    Ok(withheld)
}

pub fn load_history(path: &Path) -> Result<History, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    deserialize_history(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AddOutcome;

    #[test]
    fn roundtrip_and_sensitive_withheld() {
        let mut h = History::default();
        h.add("line one\nline two\ttabbed \\ slash", Source::Manual, 100);
        h.add("https://example.com", Source::Captured, 200);
        h.add("ghp_1234567890abcdefghij", Source::Captured, 300);
        if let AddOutcome::Added(id) = h.add("pinned note", Source::Manual, 400) {
            h.toggle_pin(id);
        }
        let (text, withheld) = serialize_history(&h);
        assert_eq!(withheld, 1);
        assert!(!text.contains("ghp_"), "secret must not reach disk");
        let back = deserialize_history(&text).unwrap();
        assert_eq!(back.entries.len(), 3);
        assert!(back
            .entries
            .iter()
            .any(|e| e.text.contains("line two\ttabbed")));
        assert_eq!(back.pinned_count(), 1);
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
        assert!(deserialize_history("nope").is_err());
        assert!(deserialize_history("crabby-clipboard-history 1\nentry x 1 0 0 hi").is_err());
    }
}
