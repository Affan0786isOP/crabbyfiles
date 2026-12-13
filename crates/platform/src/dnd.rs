//! Drag-and-drop protocol logic (XDND on X11; same shapes reused elsewhere).
//! Pure functions: URI-list encode/parse, action negotiation. No display needed.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropAction {
    Copy,
    Move,
    Link,
    Ask,
    Private,
}

impl DropAction {
    pub fn xdnd_atom_name(self) -> &'static str {
        match self {
            DropAction::Copy => "XdndActionCopy",
            DropAction::Move => "XdndActionMove",
            DropAction::Link => "XdndActionLink",
            DropAction::Ask => "XdndActionAsk",
            DropAction::Private => "XdndActionPrivate",
        }
    }
    pub fn from_xdnd_atom_name(name: &str) -> Option<Self> {
        match name {
            "XdndActionCopy" => Some(DropAction::Copy),
            "XdndActionMove" => Some(DropAction::Move),
            "XdndActionLink" => Some(DropAction::Link),
            "XdndActionAsk" => Some(DropAction::Ask),
            "XdndActionPrivate" => Some(DropAction::Private),
            _ => None,
        }
    }
}

/// XDND protocol version we speak (XdndAware property value).
pub const XDND_VERSION: u32 = 5;
/// MIME types we accept for file drops, in preference order.
pub const ACCEPTED_TYPES: [&str; 2] = ["text/uri-list", "text/plain"];

pub fn accepts_type(mime: &str) -> bool {
    ACCEPTED_TYPES.contains(&mime)
}

/// Choose an action: prefer the source's suggested action if we support it,
/// else Copy. Ctrl forces Copy, Shift forces Move (common convention).
pub fn negotiate_action(suggested: Option<DropAction>, ctrl: bool, shift: bool) -> DropAction {
    if shift {
        return DropAction::Move;
    }
    if ctrl {
        return DropAction::Copy;
    }
    match suggested {
        Some(DropAction::Copy) | Some(DropAction::Move) | Some(DropAction::Link) => {
            suggested.unwrap()
        }
        _ => DropAction::Copy,
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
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

fn percent_encode_path(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Parse a `text/uri-list` payload into local paths. Comments (#) and
/// non-file URIs are skipped; `file://host/path` with empty/localhost host ok.
pub fn parse_uri_list(data: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in data.lines() {
        let line = line.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("file://") {
            let path = if let Some(p) = rest.strip_prefix("localhost") {
                p
            } else if rest.starts_with('/') {
                rest
            } else {
                continue; // remote host
            };
            out.push(PathBuf::from(percent_decode(path)));
        } else if line.starts_with('/') {
            out.push(PathBuf::from(line)); // plain path fallback (text/plain)
        }
    }
    out
}

/// Encode local paths as a `text/uri-list` payload (CRLF separated).
pub fn encode_uri_list(paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for p in paths {
        out.push_str("file://");
        out.push_str(&percent_encode_path(&p.to_string_lossy()));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_list_round_trip() {
        let paths = vec![
            PathBuf::from("/home/user/My Documents/report #1.pdf"),
            PathBuf::from("/tmp/a+b.txt"),
        ];
        let encoded = encode_uri_list(&paths);
        assert!(encoded.contains("%20") && encoded.contains("%23"));
        assert_eq!(parse_uri_list(&encoded), paths);
    }

    #[test]
    fn parse_skips_comments_and_remote() {
        let data = "# comment\r\nfile:///tmp/x.txt\r\nfile://otherhost/share/y\r\nhttps://example.com/z\r\n/plain/path\r\n";
        assert_eq!(
            parse_uri_list(data),
            vec![PathBuf::from("/tmp/x.txt"), PathBuf::from("/plain/path")]
        );
        assert_eq!(
            parse_uri_list("file://localhost/tmp/a"),
            vec![PathBuf::from("/tmp/a")]
        );
    }

    #[test]
    fn action_negotiation() {
        assert_eq!(
            negotiate_action(Some(DropAction::Move), false, false),
            DropAction::Move
        );
        assert_eq!(
            negotiate_action(Some(DropAction::Move), true, false),
            DropAction::Copy
        );
        assert_eq!(
            negotiate_action(Some(DropAction::Copy), false, true),
            DropAction::Move
        );
        assert_eq!(negotiate_action(None, false, false), DropAction::Copy);
        assert_eq!(
            negotiate_action(Some(DropAction::Ask), false, false),
            DropAction::Copy
        );
        assert!(accepts_type("text/uri-list") && !accepts_type("image/png"));
        assert_eq!(
            DropAction::from_xdnd_atom_name("XdndActionLink"),
            Some(DropAction::Link)
        );
    }
}
