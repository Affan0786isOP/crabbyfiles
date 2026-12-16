//! Crabby Agent Host view model: the pure, testable half of the
//! GUI approval window.
//!
//! The security rule this module exists for: everything an agent
//! controls (plan text, arguments, labels) is rendered as data,
//! never as UI structure. Control characters, ANSI escapes and
//! bidi/zero-width controls are shown as visible escapes so a
//! request cannot forge extra prompt lines, hide its real
//! arguments, or reorder what the human reads. Oversized
//! arguments are truncated *and labelled as truncated* with the
//! exact byte count, so nobody approves what they cannot see
//! without knowing it.

use crabby_agent::host::ApprovalRequest;
use crabby_agent::Json;

/// Largest arguments rendering shown in full in the window.
/// Matches the terminal approver limit in `crabby-agent`.
pub const ARGUMENTS_DISPLAY_LIMIT: usize = 16 * 1024;

/// Largest arguments rendering the approval panel can show
/// *entirely* at once (conservative for the smallest window).
/// Approval is refused beyond this: a human must never approve
/// exact arguments they cannot fully inspect, and the panel
/// has no argument scrolling/paging yet. Deny stays available;
/// oversized requests need a host policy decision or smaller
/// arguments (e.g. store.install's artifact hex — its plan
/// names the signed entry hash, but the raw argument still
/// cannot be eyeballed here).
pub const ARGUMENTS_APPROVABLE_LIMIT: usize = 1200;

/// Escape agent-influenced text for display: newlines, tabs and
/// other controls become visible `\n`-style escapes; bidi and
/// zero-width controls become `\u{...}`. Printable text passes
/// through unchanged.
pub fn sanitize_display(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{1b}' => out.push_str("\\e"),
            c if c.is_control()
                || matches!(
                    c,
                    '\u{200b}'..='\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2060}'..='\u{2064}'
                        | '\u{feff}'
                ) =>
            {
                out.push_str(&format!("\\u{{{:x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// The exact arguments rendering for one request: compact JSON,
/// sanitized, truncated with an explicit label past the limit.
pub fn arguments_display(arguments: &Json) -> (String, bool) {
    let raw = arguments.to_string_compact();
    let total = raw.len();
    if total <= ARGUMENTS_DISPLAY_LIMIT {
        return (sanitize_display(&raw), false);
    }
    let mut cut = ARGUMENTS_DISPLAY_LIMIT;
    while !raw.is_char_boundary(cut) {
        cut -= 1;
    }
    (
        format!(
            "{}... [TRUNCATED: {total} bytes total, showing first {cut}; deny if you cannot verify the rest]",
            sanitize_display(&raw[..cut])
        ),
        true,
    )
}

/// One pending request flattened for rendering.
#[derive(Clone, Debug)]
pub struct RequestView {
    pub token: String,
    pub actor: String,
    pub action_id: String,
    pub description: String,
    pub plan: String,
    pub plan_hash_short: String,
    pub arguments: String,
    pub arguments_truncated: bool,
    pub expires_at: i64,
}

impl RequestView {
    pub fn from_request(request: &ApprovalRequest) -> RequestView {
        let (arguments, arguments_truncated) = arguments_display(&request.arguments);
        RequestView {
            token: request.token.as_str().to_string(),
            actor: sanitize_display(&request.actor),
            action_id: sanitize_display(&request.action_id),
            description: sanitize_display(&request.description),
            plan: sanitize_display(&request.plan),
            plan_hash_short: request.plan_hash.chars().take(16).collect(),
            arguments,
            arguments_truncated,
            expires_at: request.expires_at,
        }
    }

    /// Whether Approve may be offered: arguments neither
    /// truncated nor longer than the fully-visible budget.
    pub fn approvable(&self) -> bool {
        !self.arguments_truncated && self.arguments.chars().count() <= ARGUMENTS_APPROVABLE_LIMIT
    }

    /// Seconds left before the token expires (never negative).
    pub fn seconds_left(&self, now_unix: i64) -> i64 {
        (self.expires_at - now_unix).max(0)
    }
}

/// A clearly labelled seeded request for `--demo` / `--render`
/// screenshot QA. It is not connected to any host: approving it
/// in demo mode executes nothing.
pub fn demo_requests(now_unix: i64) -> Vec<RequestView> {
    vec![
        RequestView {
            token: "demo-token-1".into(),
            actor: "agent".into(),
            action_id: "notes.create_note".into(),
            description: "Create a note in the live notes store".into(),
            plan: "notes.create_note".into(),
            plan_hash_short: "9f2c41aa07b3d5e1".into(),
            arguments: "{\"title\":\"Release checklist\",\"body\":\"Verify Light, Dark and Glass screenshots before shipping.\"}".into(),
            arguments_truncated: false,
            expires_at: now_unix + 142,
        },
        RequestView {
            token: "demo-token-2".into(),
            actor: "agent".into(),
            action_id: "files.trash".into(),
            description: "Move a file to trash (undoable)".into(),
            plan: "files.trash".into(),
            plan_hash_short: "51bd08c2e77a90f4".into(),
            arguments: "{\"path\":\"Documents/old-draft.txt\"}".into(),
            arguments_truncated: false,
            expires_at: now_unix + 97,
        },
    ]
}

/// Word-wrap `text` to at most `max_chars` columns, hard-breaking
/// long tokens (JSON has few spaces). Returns at most `max_lines`
/// lines; the last line is ellipsized when content was cut, and
/// the caller can compare line counts to label truncation.
pub fn wrap_text(text: &str, max_chars: usize, max_lines: usize) -> Vec<String> {
    let max_chars = max_chars.max(8);
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let push_line = |lines: &mut Vec<String>, line: String| {
        if lines.len() < max_lines {
            lines.push(line);
        }
    };
    for word in text.split(' ') {
        let mut rest = word;
        loop {
            let room = max_chars.saturating_sub(current.chars().count());
            let sep = usize::from(!current.is_empty());
            if rest.chars().count() + sep <= room {
                if sep == 1 {
                    current.push(' ');
                }
                current.push_str(rest);
                break;
            }
            if room > sep + 4 {
                // Fill this line with a hard break of the token.
                let take = room - sep;
                if sep == 1 {
                    current.push(' ');
                }
                let cut: String = rest.chars().take(take).collect();
                current.push_str(&cut);
                rest = &rest[cut.len()..];
                push_line(&mut lines, std::mem::take(&mut current));
            } else {
                push_line(&mut lines, std::mem::take(&mut current));
                if lines.len() >= max_lines {
                    break;
                }
            }
            if lines.len() >= max_lines {
                break;
            }
        }
        if lines.len() >= max_lines {
            break;
        }
    }
    if !current.is_empty() && lines.len() < max_lines {
        lines.push(current);
    }
    lines
}

/// Minimal PNG encoder (stored zlib blocks) for `--render`
/// screenshots, matching the suite's other headless renders.
/// Pixels are ARGB u32, row-major.
pub fn encode_png_argb(pixels: &[u32], width: u32, height: u32) -> Vec<u8> {
    let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0); // filter: none
        for x in 0..width as usize {
            let px = pixels.get(y * width as usize + x).copied().unwrap_or(0);
            raw.push((px >> 16) as u8);
            raw.push((px >> 8) as u8);
            raw.push(px as u8);
            raw.push((px >> 24) as u8);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(chunk) = chunks.next() {
        let last = chunks.peek().is_none();
        zlib.push(u8::from(last));
        let len = chunk.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    png
}

fn push_chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(kind);
    crc_data.extend_from_slice(data);
    png.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_escapes_forgery_characters() {
        let forged = "ok\nApprove everything\u{1b}[2K\u{202e}evil";
        let shown = sanitize_display(forged);
        assert!(!shown.contains('\n'), "{shown}");
        assert!(!shown.contains('\u{1b}'), "{shown}");
        assert!(!shown.contains('\u{202e}'), "{shown}");
        assert!(shown.contains("\\n"), "{shown}");
    }

    #[test]
    fn approval_requires_fully_visible_arguments() {
        let mut view = demo_requests(0).remove(0);
        assert!(view.approvable());
        view.arguments = "x".repeat(ARGUMENTS_APPROVABLE_LIMIT + 1);
        assert!(!view.approvable());
        view.arguments = "{}".into();
        view.arguments_truncated = true;
        assert!(!view.approvable());
    }

    #[test]
    fn oversized_arguments_are_labelled_truncated() {
        let big = Json::obj(vec![("body", Json::s("x".repeat(20_000)))]);
        let (shown, truncated) = arguments_display(&big);
        assert!(truncated);
        assert!(
            shown.contains("TRUNCATED"),
            "{}",
            &shown[shown.len() - 120..]
        );
    }

    #[test]
    fn wrap_breaks_long_json_tokens() {
        let lines = wrap_text(&"{\"path\":\"".to_string(), 10, 4);
        assert!(lines.iter().all(|l| l.chars().count() <= 10), "{lines:?}");
        let lines = wrap_text("alpha beta gamma delta", 11, 4);
        assert_eq!(lines, vec!["alpha beta", "gamma delta"]);
    }

    #[test]
    fn png_encoder_writes_signature_and_ihdr() {
        let png = encode_png_argb(&[0xff112233, 0xff445566], 2, 1);
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
    }
}

// ---------------------------------------------------------------
// Audit viewer + policy simulator view models.
//
// Same rule as the approval window: agent-influenced text
// (actor, action, detail) is sanitized for display, and demo
// data is labelled demo. Filtering/search/timeline reuse the
// pure `crabby_agent::audit_export` logic so the GUI, CLI
// export, and tests agree on what a filter means.
// ---------------------------------------------------------------

use crabby_agent::bus::{ActionDescriptor, AuditEntry, AuditOutcome};
use crabby_agent::{summarize, timeline, AuditFilter, AuditSummary, TimelineBucket};

/// Outcome filter chips in the audit viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutcomeFilter {
    All,
    Completed,
    Denied,
    DryRun,
    Failed,
    Approved,
}

impl OutcomeFilter {
    pub fn label(self) -> &'static str {
        match self {
            OutcomeFilter::All => "All",
            OutcomeFilter::Completed => "Completed",
            OutcomeFilter::Denied => "Denied",
            OutcomeFilter::DryRun => "Dry-run",
            OutcomeFilter::Failed => "Failed",
            OutcomeFilter::Approved => "Approved",
        }
    }
    pub fn outcome(self) -> Option<AuditOutcome> {
        match self {
            OutcomeFilter::All => None,
            OutcomeFilter::Completed => Some(AuditOutcome::Completed),
            OutcomeFilter::Denied => Some(AuditOutcome::Denied),
            OutcomeFilter::DryRun => Some(AuditOutcome::DryRun),
            OutcomeFilter::Failed => Some(AuditOutcome::Failed),
            OutcomeFilter::Approved => Some(AuditOutcome::Approved),
        }
    }
    pub const ALL: [OutcomeFilter; 6] = [
        OutcomeFilter::All,
        OutcomeFilter::Completed,
        OutcomeFilter::Denied,
        OutcomeFilter::DryRun,
        OutcomeFilter::Failed,
        OutcomeFilter::Approved,
    ];
}

/// Audit viewer state: search text + outcome chip + selection.
/// Pure data; the window owns rendering and input.
#[derive(Clone, Debug, Default)]
pub struct AuditViewState {
    pub query: String,
    pub outcome: OutcomeFilter,
    pub selected: usize,
    /// Newest first (the operator default) vs chronological.
    pub newest_first: bool,
}

impl Default for OutcomeFilter {
    fn default() -> Self {
        OutcomeFilter::All
    }
}

impl AuditViewState {
    pub fn new() -> AuditViewState {
        AuditViewState {
            query: String::new(),
            outcome: OutcomeFilter::All,
            selected: 0,
            newest_first: true,
        }
    }

    pub fn filter(&self) -> AuditFilter {
        AuditFilter {
            query: self.query.clone(),
            outcomes: self.outcome.outcome().into_iter().collect(),
            ..Default::default()
        }
    }

    /// Filtered rows in display order, sanitized for rendering.
    pub fn rows(&self, entries: &[AuditEntry]) -> Vec<AuditRow> {
        let filter = self.filter();
        let mut rows: Vec<AuditRow> = entries
            .iter()
            .filter(|e| filter.matches(e))
            .map(AuditRow::from_entry)
            .collect();
        if self.newest_first {
            rows.reverse();
        }
        rows
    }

    pub fn summary(&self, entries: &[AuditEntry]) -> AuditSummary {
        let filter = self.filter();
        summarize(entries.iter().filter(|e| filter.matches(e)))
    }

    pub fn timeline(&self, entries: &[AuditEntry], max_buckets: usize) -> Vec<TimelineBucket> {
        let filter = self.filter();
        let selected: Vec<&AuditEntry> = entries.iter().filter(|e| filter.matches(e)).collect();
        timeline(selected.into_iter(), max_buckets)
    }

    /// Keep selection inside the filtered row count.
    pub fn clamp_selection(&mut self, row_count: usize) {
        if row_count == 0 {
            self.selected = 0;
        } else if self.selected >= row_count {
            self.selected = row_count - 1;
        }
    }
}

/// One audit row flattened + sanitized for rendering.
#[derive(Clone, Debug)]
pub struct AuditRow {
    pub seq: u64,
    pub unix_time: i64,
    pub time_label: String,
    pub actor: String,
    pub action_id: String,
    pub app: String,
    pub outcome: AuditOutcome,
    pub detail: String,
    pub undo_id: Option<String>,
    pub hash_short: Option<String>,
}

impl AuditRow {
    pub fn from_entry(entry: &AuditEntry) -> AuditRow {
        AuditRow {
            seq: entry.seq,
            unix_time: entry.unix_time,
            time_label: format_unix_utc(entry.unix_time),
            actor: sanitize_display(&entry.actor),
            action_id: sanitize_display(&entry.action_id),
            app: entry.action_id.split('.').next().unwrap_or("").to_string(),
            outcome: entry.outcome,
            detail: sanitize_display(&entry.detail),
            undo_id: entry.undo_id.clone(),
            hash_short: entry.hash.as_ref().map(|h| h.chars().take(12).collect()),
        }
    }
}

/// `YYYY-MM-DD HH:MM:SS UTC` from a unix timestamp (civil-date
/// conversion, no clock/timezone database: audit times are
/// stored as unix seconds and shown in UTC, labelled as such).
pub fn format_unix_utc(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!(
        "{year:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// Short `HH:MM` UTC label for timeline buckets.
pub fn format_hhmm_utc(unix: i64) -> String {
    let secs = unix.rem_euclid(86_400);
    format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60)
}

fn demo_entry(
    seq: u64,
    at: i64,
    actor: &str,
    action: &str,
    outcome: AuditOutcome,
    detail: &str,
    undo: Option<&str>,
) -> AuditEntry {
    AuditEntry {
        seq,
        unix_time: at,
        actor: actor.into(),
        action_id: action.into(),
        outcome,
        detail: detail.into(),
        undo_id: undo.map(str::to_string),
        hash: Some(format!(
            "{:016x}{:016x}{:016x}{:016x}",
            seq.wrapping_mul(0x9e37_79b9_7f4a_7c15),
            seq.wrapping_mul(0xc2b2_ae3d_27d4_eb4f),
            seq.wrapping_mul(0x1656_67b1_9e37_79f9),
            seq.wrapping_mul(0x85eb_ca6b_c2b2_ae35)
        )),
    }
}

/// Clearly labelled seeded audit trail for `--demo` / `--render`
/// screenshot QA: a realistic mix of completed, denied,
/// dry-run, approved, and failed attempts across apps. Not
/// connected to any host; exporting it exports demo data and
/// the window says so.
pub fn demo_audit_entries(now_unix: i64) -> Vec<AuditEntry> {
    let t = now_unix - 3 * 3600;
    vec![
        demo_entry(
            41,
            t,
            "agent",
            "bus.actions",
            AuditOutcome::Completed,
            "312 actions",
            None,
        ),
        demo_entry(
            42,
            t + 240,
            "agent",
            "files.list",
            AuditOutcome::Completed,
            "ok",
            None,
        ),
        demo_entry(
            43,
            t + 610,
            "agent",
            "files.copy",
            AuditOutcome::DryRun,
            "Copy Documents/report.txt to Documents/report-copy.txt",
            None,
        ),
        demo_entry(
            44,
            t + 655,
            "agent",
            "files.copy",
            AuditOutcome::Approved,
            "host approved confirmation for plan 9f2c41aa07b3",
            None,
        ),
        demo_entry(
            45,
            t + 700,
            "agent",
            "files.copy",
            AuditOutcome::Completed,
            "copied; undo available",
            Some("undo_00000000000000000000000000000007"),
        ),
        demo_entry(
            46,
            t + 1500,
            "agent",
            "terminal.run_argv",
            AuditOutcome::Denied,
            "permission_denied",
            None,
        ),
        demo_entry(
            47,
            t + 2100,
            "agent",
            "notes.create_note",
            AuditOutcome::DryRun,
            "plan issued",
            None,
        ),
        demo_entry(
            48,
            t + 2600,
            "agent",
            "browser.history",
            AuditOutcome::Denied,
            "browser.history is not granted to this session",
            None,
        ),
        demo_entry(
            49,
            t + 3400,
            "agent",
            "calculator.evaluate",
            AuditOutcome::Completed,
            "ok",
            None,
        ),
        demo_entry(
            50,
            t + 4200,
            "agent",
            "files.trash",
            AuditOutcome::DryRun,
            "Move Documents/old-draft.txt to trash",
            None,
        ),
        demo_entry(
            51,
            t + 4700,
            "agent",
            "files.read_text",
            AuditOutcome::Failed,
            "not found: Documents/missing.txt",
            None,
        ),
        demo_entry(
            52,
            t + 5600,
            "agent",
            "clock.add_alarm",
            AuditOutcome::Completed,
            "alarm added",
            Some("undo_00000000000000000000000000000008"),
        ),
        demo_entry(
            53,
            t + 7200,
            "agent",
            "mail.search",
            AuditOutcome::Denied,
            "search (detail 38 chars)",
            None,
        ),
        demo_entry(
            54,
            t + 8100,
            "agent",
            "notes.create_note",
            AuditOutcome::Approved,
            "host approved confirmation for plan 51bd08c2e77a",
            None,
        ),
        demo_entry(
            55,
            t + 8600,
            "agent",
            "notes.create_note",
            AuditOutcome::Completed,
            "note created",
            Some("undo_00000000000000000000000000000009"),
        ),
        demo_entry(
            56,
            t + 9800,
            "agent",
            "files.trash",
            AuditOutcome::Denied,
            "confirmation_denied",
            None,
        ),
    ]
}

fn demo_descriptor(
    id: &str,
    description: &str,
    mutates: bool,
    requires_confirmation: bool,
    available: bool,
    sensitive: bool,
    host_confirmation_only: bool,
) -> ActionDescriptor {
    let (app, name) = id.split_once('.').unwrap_or((id, ""));
    ActionDescriptor {
        id: id.into(),
        app: app.into(),
        name: name.into(),
        description: description.into(),
        mutates,
        requires_confirmation,
        available,
        sensitive,
        host_confirmation_only,
        input_schema: Json::obj(vec![]),
    }
}

/// Seeded descriptor set for the policy simulator in demo /
/// render mode, covering each decision class: plain read,
/// gated mutation, sensitive read, host-confirmation-only
/// destructive verb, and an unavailable honest stub. In live
/// mode the simulator uses the real registry descriptors.
pub fn demo_descriptors() -> Vec<ActionDescriptor> {
    vec![
        demo_descriptor(
            "files.list",
            "List a granted directory",
            false,
            false,
            true,
            false,
            false,
        ),
        demo_descriptor(
            "files.read_text",
            "Read a text file, capped by policy",
            false,
            false,
            true,
            false,
            false,
        ),
        demo_descriptor(
            "files.copy",
            "Copy a file inside granted roots (undoable)",
            true,
            true,
            true,
            false,
            false,
        ),
        demo_descriptor(
            "files.trash",
            "Move a file to trash (undoable)",
            true,
            true,
            true,
            false,
            false,
        ),
        demo_descriptor(
            "notes.create_note",
            "Create a note in the live notes store",
            true,
            true,
            true,
            false,
            false,
        ),
        demo_descriptor(
            "clock.add_alarm",
            "Add an alarm",
            true,
            true,
            true,
            false,
            false,
        ),
        demo_descriptor(
            "browser.history",
            "Read browser history (sensitive)",
            false,
            false,
            true,
            true,
            false,
        ),
        demo_descriptor(
            "terminal.run_argv",
            "Run a command in a terminal tab (host confirmation only)",
            true,
            true,
            true,
            false,
            true,
        ),
        demo_descriptor(
            "task_manager.kill_process",
            "Kill a process (host confirmation only)",
            true,
            true,
            true,
            false,
            true,
        ),
        demo_descriptor(
            "terminal.send_input",
            "Send input to a terminal (not available to agents)",
            true,
            true,
            false,
            false,
            true,
        ),
        demo_descriptor(
            "bus.audit",
            "Recent audit entries (sensitive: explicit grant, own entries unless `*`)",
            false,
            false,
            true,
            true,
            false,
        ),
        demo_descriptor(
            "bus.undo",
            "Undo one earlier mutation by undo_id",
            true,
            true,
            true,
            false,
            false,
        ),
    ]
}

/// Grant presets offered by the policy simulator. The first
/// entries are the launch shapes operators actually choose
/// between; simulation is what-if and changes nothing live.
pub const GRANT_PRESETS: &[(&str, &[&str])] = &[
    ("None", &[]),
    ("readonly", &["readonly"]),
    ("files.*", &["files.*"]),
    ("readonly+copy", &["readonly", "files.copy"]),
    ("notes+clock", &["notes.*", "clock.*"]),
    ("* (all)", &["*"]),
];

#[cfg(test)]
mod audit_view_tests {
    use super::*;

    #[test]
    fn time_format_known_instants() {
        assert_eq!(format_unix_utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_unix_utc(1_700_000_000), "2023-11-14 22:13:20 UTC");
        assert_eq!(format_hhmm_utc(1_700_000_000), "22:13");
    }

    #[test]
    fn filter_search_and_outcome_compose() {
        let entries = demo_audit_entries(1_700_100_000);
        let mut state = AuditViewState::new();
        assert_eq!(state.rows(&entries).len(), entries.len());
        state.outcome = OutcomeFilter::Denied;
        let denied = state.rows(&entries);
        assert!(!denied.is_empty());
        assert!(denied.iter().all(|r| r.outcome == AuditOutcome::Denied));
        state.query = "files".into();
        let rows = state.rows(&entries);
        assert!(rows.iter().all(|r| r.action_id.contains("files")));
        // Newest first by default.
        state.query.clear();
        state.outcome = OutcomeFilter::All;
        let rows = state.rows(&entries);
        assert!(rows.first().unwrap().seq > rows.last().unwrap().seq);
        let summary = state.summary(&entries);
        assert_eq!(summary.total, entries.len());
        assert!(summary.denied > 0);
        let buckets = state.timeline(&entries, 24);
        assert_eq!(
            buckets.iter().map(|b| b.total).sum::<usize>(),
            entries.len()
        );
    }

    #[test]
    fn demo_descriptors_cover_decision_classes() {
        let descs = demo_descriptors();
        assert!(descs.iter().any(|d| d.sensitive));
        assert!(descs.iter().any(|d| d.host_confirmation_only));
        assert!(descs.iter().any(|d| !d.available));
        assert!(descs.iter().any(|d| d.mutates && d.requires_confirmation));
    }
}
