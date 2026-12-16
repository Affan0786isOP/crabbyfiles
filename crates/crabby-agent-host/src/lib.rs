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
