//! Audit log filtering, summary, timeline, and export
//! (JSON / CSV) with secret redaction.
//!
//! The audit trail already avoids recording secrets at the
//! source (sensitive/host-only actions record outcome codes,
//! search actions record lengths, tokens are stored hashed).
//! Export is still a *new* disclosure surface — a file the
//! operator may attach to a bug report or hand to an auditor —
//! so export redacts defensively on the way out:
//!
//! - confirmation/session token strings (`ct_…`, `sess_…`),
//!   bearer credentials, and `key=value` / `"key": "value"`
//!   secrets (password, token, api_key, secret, authorization,
//!   cookie, …) are replaced, wherever they appear in detail
//!   or actor text;
//! - details of sensitive / host-confirmation-only actions
//!   are forced to outcome-code shape (defense in depth: an
//!   older or buggier writer may have recorded more);
//! - home-directory paths are shortened to `~/…` by default;
//! - CSV cells are RFC 4180 quoted *and* spreadsheet
//!   formula-injection neutralised (leading `= + - @` etc.).
//!
//! Redaction is on by default and must be explicitly opted
//! out of ([`ExportOptions::redact_secrets`]); the export
//! envelope states which mode produced it. Export never
//! mutates the log, and exporting a persistent log file
//! verifies its hash chain first ([`export_audit_file`]) so a
//! tampered trail is refused, not laundered into a clean CSV.

use std::collections::BTreeMap;
use std::path::Path;

use crate::bus::{AuditEntry, AuditOutcome, Registry};
use crate::json::Json;

/// Which entries an export / viewer shows. All fields are
/// conjunctive; empty means "everything".
#[derive(Clone, Debug, Default)]
pub struct AuditFilter {
    /// Case-insensitive substring over actor, action, outcome
    /// label, and detail.
    pub query: String,
    pub actor: Option<String>,
    /// App prefix (`files` matches `files.copy`).
    pub app: Option<String>,
    /// Exact action id.
    pub action: Option<String>,
    /// Allowed outcomes; empty = all.
    pub outcomes: Vec<AuditOutcome>,
    pub since_unix: Option<i64>,
    pub until_unix: Option<i64>,
    pub min_seq: Option<u64>,
    pub max_seq: Option<u64>,
}

impl AuditFilter {
    pub fn matches(&self, entry: &AuditEntry) -> bool {
        if let Some(actor) = &self.actor {
            if &entry.actor != actor {
                return false;
            }
        }
        if let Some(app) = &self.app {
            let entry_app = entry.action_id.split('.').next().unwrap_or("");
            if entry_app != app {
                return false;
            }
        }
        if let Some(action) = &self.action {
            if &entry.action_id != action {
                return false;
            }
        }
        if !self.outcomes.is_empty() && !self.outcomes.contains(&entry.outcome) {
            return false;
        }
        if self.since_unix.is_some_and(|since| entry.unix_time < since) {
            return false;
        }
        if self.until_unix.is_some_and(|until| entry.unix_time > until) {
            return false;
        }
        if self.min_seq.is_some_and(|min| entry.seq < min) {
            return false;
        }
        if self.max_seq.is_some_and(|max| entry.seq > max) {
            return false;
        }
        if !self.query.is_empty() {
            let needle = self.query.to_ascii_lowercase();
            let haystack = format!(
                "{} {} {} {}",
                entry.actor,
                entry.action_id,
                entry.outcome.label(),
                entry.detail
            )
            .to_ascii_lowercase();
            if !haystack.contains(&needle) {
                return false;
            }
        }
        true
    }

    pub fn apply<'a>(&self, entries: &'a [AuditEntry]) -> Vec<&'a AuditEntry> {
        entries.iter().filter(|e| self.matches(e)).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Json,
    Csv,
}

impl ExportFormat {
    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Json => "json",
            ExportFormat::Csv => "csv",
        }
    }
    pub fn parse(s: &str) -> Option<ExportFormat> {
        match s.to_ascii_lowercase().as_str() {
            "json" => Some(ExportFormat::Json),
            "csv" => Some(ExportFormat::Csv),
            _ => None,
        }
    }
    pub fn extension(self) -> &'static str {
        self.label()
    }
}

#[derive(Clone, Debug)]
pub struct ExportOptions {
    /// Replace token/secret-shaped substrings. Default on;
    /// turning it off is an explicit operator decision and is
    /// recorded in the export envelope.
    pub redact_secrets: bool,
    /// Shorten `/home/<user>/…`, `/Users/<user>/…`, and
    /// `C:\Users\<user>\…` to `~/…`. Default on.
    pub redact_home_paths: bool,
    /// Include the hash-chain hash per entry (lets an auditor
    /// verify against the `.head` anchor). Default on: a hash
    /// is a commitment, not a secret.
    pub include_hash: bool,
    /// Include undo ids. Default on (opaque, already spent or
    /// host-gated); turn off for the most conservative export.
    pub include_undo_id: bool,
    /// Action ids whose detail must be forced to outcome-code
    /// shape (sensitive / host-confirmation-only actions).
    pub sensitive_actions: Vec<String>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions {
            redact_secrets: true,
            redact_home_paths: true,
            include_hash: true,
            include_undo_id: true,
            sensitive_actions: Vec::new(),
        }
    }
}

const SENSITIVE_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "token",
    "confirmation_token",
    "_confirmation_token",
    "api_key",
    "apikey",
    "secret",
    "client_secret",
    "authorization",
    "auth",
    "cookie",
    "session",
    "session_id",
    "private_key",
    "access_key",
    "bearer",
];

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/' | '=')
}

/// Replace `ct_<hex…>` / `sess_<hex…>` token strings.
fn redact_prefixed_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let found = ["ct_", "sess_"]
            .iter()
            .filter_map(|prefix| rest.find(prefix).map(|i| (i, *prefix)))
            .min_by_key(|(i, _)| *i);
        let Some((idx, prefix)) = found else {
            out.push_str(rest);
            break;
        };
        // Require a plausible token body so ordinary words
        // containing the prefix survive.
        let after = &rest[idx + prefix.len()..];
        let body_len = after
            .chars()
            .take_while(|c| c.is_ascii_hexdigit())
            .map(char::len_utf8)
            .sum::<usize>();
        if body_len < 16 {
            out.push_str(&rest[..idx + prefix.len()]);
            rest = after;
            continue;
        }
        out.push_str(&rest[..idx]);
        out.push_str(prefix);
        out.push_str("[redacted]");
        rest = &after[body_len..];
    }
    out
}

/// Replace values of sensitive `key=value`, `key: value`, and
/// `"key": "value"` pairs, plus `Bearer <credential>`.
fn redact_key_values(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for key in SENSITIVE_KEYS {
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(key) {
            let key_start = search_from + rel;
            let key_end = key_start + key.len();
            search_from = key_end;
            // Word-boundary-ish: preceding char must not extend
            // the key name (so `tokenizer=` survives).
            if key_start > 0 {
                let prev = text[..key_start].chars().next_back().unwrap_or(' ');
                if prev.is_ascii_alphanumeric() || prev == '_' {
                    // Still allow quoted JSON keys: `"token"`.
                    if prev != '"' {
                        continue;
                    }
                }
            }
            let mut i = key_end;
            let bytes = text.as_bytes();
            // Optional closing quote (JSON), spaces, separator.
            if bytes.get(i) == Some(&b'"') {
                i += 1;
            }
            while bytes.get(i).is_some_and(|b| *b == b' ' || *b == b'\t') {
                i += 1;
            }
            let is_bearer = *key == "bearer";
            if is_bearer {
                // `Bearer <credential>`: separator is whitespace.
                if i == key_end {
                    continue;
                }
            } else {
                match bytes.get(i) {
                    Some(b'=') | Some(b':') => i += 1,
                    _ => continue,
                }
                while bytes.get(i).is_some_and(|b| *b == b' ' || *b == b'\t') {
                    i += 1;
                }
            }
            // Value: quoted string, or run of token chars.
            let value_start = i;
            let value_end = if bytes.get(i) == Some(&b'"') {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] != b'"' {
                    if bytes[j] == b'\\' {
                        j += 1;
                    }
                    j += 1;
                }
                (j + 1).min(bytes.len())
            } else {
                let mut j = i;
                while j < bytes.len() {
                    let c = text[j..].chars().next().unwrap_or(' ');
                    if is_token_char(c) {
                        j += c.len_utf8();
                    } else {
                        break;
                    }
                }
                j
            };
            if value_end > value_start {
                spans.push((value_start, value_end));
            }
        }
    }
    if spans.is_empty() {
        return text.to_string();
    }
    spans.sort_unstable();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end) in spans {
        if start < cursor {
            continue; // overlapping span already redacted
        }
        out.push_str(&text[cursor..start]);
        out.push_str("[redacted]");
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn redact_home_paths(text: &str) -> String {
    let mut out = text.to_string();
    for prefix in ["/home/", "/Users/"] {
        loop {
            let Some(idx) = out.find(prefix) else { break };
            let after = &out[idx + prefix.len()..];
            let user_len = after
                .chars()
                .take_while(|c| *c != '/' && !c.is_whitespace() && !matches!(c, '"' | '\'' | ','))
                .map(char::len_utf8)
                .sum::<usize>();
            if user_len == 0 {
                break;
            }
            out = format!("{}~{}", &out[..idx], &after[user_len..]);
        }
    }
    // Windows: C:\Users\<user>\… (any drive letter).
    let lower = out.to_ascii_lowercase();
    if let Some(idx) = lower.find(":\\users\\") {
        if idx >= 1 {
            let after = &out[idx + ":\\users\\".len()..];
            let user_len = after
                .chars()
                .take_while(|c| *c != '\\' && !c.is_whitespace() && !matches!(c, '"' | '\''))
                .map(char::len_utf8)
                .sum::<usize>();
            if user_len > 0 {
                out = format!("{}~{}", &out[..idx - 1], &after[user_len..]);
            }
        }
    }
    out
}

/// Redact one free-text field for export/display.
pub fn redact_text(text: &str, options: &ExportOptions) -> String {
    let mut out = text.to_string();
    if options.redact_secrets {
        out = redact_prefixed_tokens(&out);
        out = redact_key_values(&out);
    }
    if options.redact_home_paths {
        out = redact_home_paths(&out);
    }
    out
}

/// Detail as it may leave the host: sensitive/host-only
/// actions keep only outcome-code-shaped detail.
pub fn export_detail(entry: &AuditEntry, options: &ExportOptions) -> String {
    if options
        .sensitive_actions
        .iter()
        .any(|a| a == &entry.action_id)
    {
        let detail = entry.detail.trim();
        let code_shaped = !detail.is_empty()
            && detail.len() <= 64
            && detail.chars().all(|c| {
                c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || matches!(c, '_' | ' ' | '(' | ')' | '-')
            });
        if !code_shaped {
            return "[redacted: sensitive action detail]".into();
        }
    }
    redact_text(&entry.detail, options)
}

fn entry_json(entry: &AuditEntry, options: &ExportOptions) -> Json {
    let mut pairs = vec![
        ("seq", Json::Num(entry.seq as f64)),
        ("unix_time", Json::Num(entry.unix_time as f64)),
        ("actor", Json::s(redact_text(&entry.actor, options))),
        ("action", Json::s(&entry.action_id)),
        ("outcome", Json::s(entry.outcome.label())),
        ("detail", Json::s(export_detail(entry, options))),
    ];
    if options.include_undo_id {
        pairs.push((
            "undo_id",
            entry.undo_id.as_ref().map(Json::s).unwrap_or(Json::Null),
        ));
    }
    if options.include_hash {
        pairs.push((
            "hash",
            entry.hash.as_ref().map(Json::s).unwrap_or(Json::Null),
        ));
    }
    Json::obj(pairs)
}

/// Pretty-print a [`Json`] value (2-space indent). The bus
/// Json type only serializes compactly; export files are for
/// humans and auditors.
pub fn pretty_json(value: &Json) -> String {
    fn write(value: &Json, indent: usize, out: &mut String) {
        match value {
            Json::Arr(items) if !items.is_empty() => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    out.push_str(&"  ".repeat(indent + 1));
                    write(item, indent + 1, out);
                    if i + 1 < items.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(indent));
                out.push(']');
            }
            Json::Obj(map) if !map.is_empty() => {
                out.push_str("{\n");
                for (i, (key, item)) in map.iter().enumerate() {
                    out.push_str(&"  ".repeat(indent + 1));
                    out.push_str(&Json::s(key).to_string_compact());
                    out.push_str(": ");
                    write(item, indent + 1, out);
                    if i + 1 < map.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(indent));
                out.push('}');
            }
            other => out.push_str(&other.to_string_compact()),
        }
    }
    let mut out = String::new();
    write(value, 0, &mut out);
    out.push('\n');
    out
}

/// Aggregate counts for the viewer header / export envelope.
#[derive(Clone, Debug, Default)]
pub struct AuditSummary {
    pub total: usize,
    pub completed: usize,
    pub denied: usize,
    pub dry_run: usize,
    pub failed: usize,
    pub approved: usize,
    pub first_unix: Option<i64>,
    pub last_unix: Option<i64>,
    /// (app, count) descending by count, then name.
    pub by_app: Vec<(String, usize)>,
    pub by_actor: Vec<(String, usize)>,
}

impl AuditSummary {
    pub fn denied_rate(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.denied as f64 / self.total as f64
        }
    }
    pub fn to_json(&self) -> Json {
        let pairs = |v: &[(String, usize)]| {
            Json::Arr(
                v.iter()
                    .map(|(k, n)| {
                        Json::obj(vec![("name", Json::s(k)), ("count", Json::Num(*n as f64))])
                    })
                    .collect(),
            )
        };
        Json::obj(vec![
            ("total", Json::Num(self.total as f64)),
            ("completed", Json::Num(self.completed as f64)),
            ("denied", Json::Num(self.denied as f64)),
            ("dry_run", Json::Num(self.dry_run as f64)),
            ("failed", Json::Num(self.failed as f64)),
            ("approved", Json::Num(self.approved as f64)),
            (
                "first_unix",
                self.first_unix
                    .map(|t| Json::Num(t as f64))
                    .unwrap_or(Json::Null),
            ),
            (
                "last_unix",
                self.last_unix
                    .map(|t| Json::Num(t as f64))
                    .unwrap_or(Json::Null),
            ),
            ("by_app", pairs(&self.by_app)),
            ("by_actor", pairs(&self.by_actor)),
        ])
    }
}

pub fn summarize<'a>(entries: impl Iterator<Item = &'a AuditEntry>) -> AuditSummary {
    let mut summary = AuditSummary::default();
    let mut by_app: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_actor: BTreeMap<String, usize> = BTreeMap::new();
    for entry in entries {
        summary.total += 1;
        match entry.outcome {
            AuditOutcome::Completed => summary.completed += 1,
            AuditOutcome::Denied => summary.denied += 1,
            AuditOutcome::DryRun => summary.dry_run += 1,
            AuditOutcome::Failed => summary.failed += 1,
            AuditOutcome::Approved => summary.approved += 1,
        }
        summary.first_unix = Some(
            summary
                .first_unix
                .map_or(entry.unix_time, |t| t.min(entry.unix_time)),
        );
        summary.last_unix = Some(
            summary
                .last_unix
                .map_or(entry.unix_time, |t| t.max(entry.unix_time)),
        );
        *by_app
            .entry(entry.action_id.split('.').next().unwrap_or("").to_string())
            .or_default() += 1;
        *by_actor.entry(entry.actor.clone()).or_default() += 1;
    }
    let sorted = |map: BTreeMap<String, usize>| {
        let mut v: Vec<(String, usize)> = map.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    };
    summary.by_app = sorted(by_app);
    summary.by_actor = sorted(by_actor);
    summary
}

/// One timeline bucket for the viewer chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimelineBucket {
    pub start_unix: i64,
    pub total: usize,
    pub denied: usize,
    pub failed: usize,
}

/// Bucket entries into at most `max_buckets` equal-width time
/// buckets spanning the entries' range (empty buckets kept,
/// so gaps are visible). Pure; no clock access.
pub fn timeline<'a>(
    entries: impl Iterator<Item = &'a AuditEntry> + Clone,
    max_buckets: usize,
) -> Vec<TimelineBucket> {
    let max_buckets = max_buckets.max(1);
    let mut first: Option<i64> = None;
    let mut last: Option<i64> = None;
    for entry in entries.clone() {
        first = Some(first.map_or(entry.unix_time, |t| t.min(entry.unix_time)));
        last = Some(last.map_or(entry.unix_time, |t| t.max(entry.unix_time)));
    }
    let (Some(first), Some(last)) = (first, last) else {
        return Vec::new();
    };
    let span = (last - first).max(0) as u64;
    // Width: smallest "nice" width keeping bucket count bounded.
    let width: i64 = [60, 300, 900, 3600, 6 * 3600, 86400, 7 * 86400]
        .into_iter()
        .find(|w| span / (*w as u64) < max_buckets as u64)
        .unwrap_or(30 * 86400);
    let start = first.div_euclid(width) * width;
    let count = (((last - start) / width) + 1).clamp(1, max_buckets as i64) as usize;
    let mut buckets: Vec<TimelineBucket> = (0..count)
        .map(|i| TimelineBucket {
            start_unix: start + i as i64 * width,
            total: 0,
            denied: 0,
            failed: 0,
        })
        .collect();
    for entry in entries {
        let idx = (((entry.unix_time - start) / width).max(0) as usize).min(count - 1);
        buckets[idx].total += 1;
        match entry.outcome {
            AuditOutcome::Denied => buckets[idx].denied += 1,
            AuditOutcome::Failed => buckets[idx].failed += 1,
            _ => {}
        }
    }
    buckets
}

/// Export filtered entries as a JSON envelope (pretty) or CSV.
pub fn export_entries(
    entries: &[AuditEntry],
    filter: &AuditFilter,
    format: ExportFormat,
    options: &ExportOptions,
    exported_at_unix: i64,
) -> String {
    let selected = filter.apply(entries);
    match format {
        ExportFormat::Json => {
            let envelope = Json::obj(vec![
                ("format", Json::s("crabby-agent-audit-export/v1")),
                ("exported_at_unix", Json::Num(exported_at_unix as f64)),
                ("redacted", Json::Bool(options.redact_secrets)),
                ("home_paths_redacted", Json::Bool(options.redact_home_paths)),
                ("entries_total", Json::Num(entries.len() as f64)),
                ("entries_exported", Json::Num(selected.len() as f64)),
                ("summary", summarize(selected.iter().copied()).to_json()),
                (
                    "entries",
                    Json::Arr(selected.iter().map(|e| entry_json(e, options)).collect()),
                ),
            ]);
            pretty_json(&envelope)
        }
        ExportFormat::Csv => export_csv(&selected, options),
    }
}

fn csv_cell(raw: &str) -> String {
    // Spreadsheet formula injection: a cell starting with
    // = + - @ (or tab/CR before them) executes as a formula
    // in Excel/Sheets. Audit detail is agent-influenced, so
    // neutralise with a leading apostrophe.
    let trimmed = raw.trim_start_matches(['\t', '\r']);
    let guarded = if trimmed.starts_with(['=', '+', '-', '@', '|', '%']) {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

fn export_csv(selected: &[&AuditEntry], options: &ExportOptions) -> String {
    let mut out = String::from("seq,unix_time,actor,action,outcome,detail,undo_id,hash\r\n");
    for entry in selected {
        let undo = if options.include_undo_id {
            entry.undo_id.as_deref().unwrap_or("")
        } else {
            ""
        };
        let hash = if options.include_hash {
            entry.hash.as_deref().unwrap_or("")
        } else {
            ""
        };
        let cells = [
            entry.seq.to_string(),
            entry.unix_time.to_string(),
            redact_text(&entry.actor, options),
            entry.action_id.clone(),
            entry.outcome.label().to_string(),
            export_detail(entry, options),
            undo.to_string(),
            hash.to_string(),
        ];
        out.push_str(
            &cells
                .iter()
                .map(|c| csv_cell(c))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push_str("\r\n");
    }
    out
}

/// Parse a persistent audit log file (hash-chained JSONL as
/// written by `foundation::audit`) into entries. The chain is
/// verified first; a corrupt/truncated log is refused rather
/// than exported. Read-only: the file is never modified.
pub fn load_audit_file(path: &Path) -> Result<Vec<AuditEntry>, String> {
    let anchor = foundation::audit::anchor_path_for(path);
    foundation::audit::verify_file(path, Some(&anchor))
        .map_err(|e| format!("audit log {} failed verification: {e}", path.display()))?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("read audit log {}: {e}", path.display()))?;
    let mut entries = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let value = Json::parse(line).map_err(|e| format!("audit log line {}: {e}", i + 1))?;
        let outcome_label = value.get("outcome").and_then(Json::as_str).unwrap_or("");
        let outcome = match outcome_label {
            "completed" => AuditOutcome::Completed,
            "denied" => AuditOutcome::Denied,
            "dry_run" => AuditOutcome::DryRun,
            "failed" => AuditOutcome::Failed,
            "approved" => AuditOutcome::Approved,
            other => {
                return Err(format!(
                    "audit log line {}: unknown outcome {other:?}",
                    i + 1
                ))
            }
        };
        // Persistent detail carries "[undo_id=…]" suffixes
        // (see Registry::record); split it back out so export
        // columns stay clean.
        let raw_detail = value.get("detail").and_then(Json::as_str).unwrap_or("");
        let (detail, undo_id) = match raw_detail.rsplit_once(" [undo_id=") {
            Some((head, tail)) if tail.ends_with(']') => (
                head.to_string(),
                Some(tail.trim_end_matches(']').to_string()),
            ),
            _ => (raw_detail.to_string(), None),
        };
        entries.push(AuditEntry {
            seq: value.get("seq").and_then(Json::as_u64).unwrap_or(0),
            unix_time: value.get("ts").and_then(Json::as_i64).unwrap_or(0),
            actor: value
                .get("actor")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string(),
            action_id: value
                .get("action")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string(),
            outcome,
            detail,
            undo_id,
            hash: value.get("hash").and_then(Json::as_str).map(str::to_string),
        });
    }
    Ok(entries)
}

/// Verify + load + export a persistent audit log file.
pub fn export_audit_file(
    path: &Path,
    filter: &AuditFilter,
    format: ExportFormat,
    options: &ExportOptions,
    exported_at_unix: i64,
) -> Result<String, String> {
    let entries = load_audit_file(path)?;
    Ok(export_entries(
        &entries,
        filter,
        format,
        options,
        exported_at_unix,
    ))
}

impl Registry {
    /// Export this registry's in-memory audit ring, with
    /// sensitive/host-only action details forced to
    /// outcome-code shape. Pure read; the log is untouched.
    pub fn export_audit(
        &self,
        filter: &AuditFilter,
        format: ExportFormat,
        options: &ExportOptions,
        exported_at_unix: i64,
    ) -> String {
        let mut options = options.clone();
        if options.sensitive_actions.is_empty() {
            options.sensitive_actions = self
                .descriptors()
                .into_iter()
                .filter(|(d, _, _)| d.sensitive || d.host_confirmation_only)
                .map(|(d, _, _)| d.id)
                .collect();
        }
        export_entries(self.audit_log(), filter, format, &options, exported_at_unix)
    }

    /// Summary over the in-memory audit ring (filtered).
    pub fn audit_summary(&self, filter: &AuditFilter) -> AuditSummary {
        summarize(self.audit_log().iter().filter(|e| filter.matches(e)))
    }
}
