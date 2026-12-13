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
/// MIME types we offer when dragging files out. Exactly three, so they
/// fit inline in XdndEnter without an XdndTypeList property (we still
/// set the property for targets that look there).
pub const OFFERED_TYPES: [&str; 3] = ["text/uri-list", "text/plain;charset=utf-8", "text/plain"];
/// Actions we offer when dragging out (XdndActionList contents).
/// Copy only for now: a Move drop would oblige the source to delete
/// the originals, which we don't do yet.
pub const OFFERED_ACTIONS: [DropAction; 1] = [DropAction::Copy];

pub fn accepts_type(mime: &str) -> bool {
    ACCEPTED_TYPES.contains(&mime)
}

// ---- XDND ClientMessage codecs -------------------------------------------
//
// All XDND messages are format-32 ClientMessages with five longs. The
// helpers below encode/decode the `data.l[]` payloads; window/atom ids
// travel as plain integers so this stays display-free and testable.

/// XdndEnter data: source window, version in the top byte of l[1] with
/// bit 0 set when more than three types are offered (full list then in
/// the source's XdndTypeList property), then up to three type atoms.
pub fn xdnd_enter_data(source: u64, version: u32, type_atoms: &[u64]) -> [i64; 5] {
    let mut data = [0i64; 5];
    data[0] = source as i64;
    data[1] = ((version.min(XDND_VERSION) as i64) << 24) | i64::from(type_atoms.len() > 3);
    for (slot, atom) in data[2..5].iter_mut().zip(type_atoms.iter()) {
        *slot = *atom as i64;
    }
    data
}

/// Parse XdndEnter data into (source, version, inline type atoms,
/// has_type_list_property).
pub fn parse_xdnd_enter(data: &[i64; 5]) -> (u64, u32, Vec<u64>, bool) {
    let version = ((data[1] >> 24) & 0xff) as u32;
    let types = data[2..5]
        .iter()
        .filter(|&&t| t != 0)
        .map(|&t| t as u64)
        .collect();
    (data[0] as u64, version, types, data[1] & 1 != 0)
}

/// Pack root coordinates for XdndPosition l[2]: x in the high half.
pub fn pack_position(x: i32, y: i32) -> i64 {
    (((x as i64) & 0xffff) << 16) | ((y as i64) & 0xffff)
}

pub fn unpack_position(packed: i64) -> (i32, i32) {
    // Coordinates are signed 16-bit halves.
    let x = ((packed >> 16) & 0xffff) as u16 as i16 as i32;
    let y = (packed & 0xffff) as u16 as i16 as i32;
    (x, y)
}

/// XdndPosition data: source, reserved, packed root coords, timestamp,
/// suggested action atom.
pub fn xdnd_position_data(
    source: u64,
    x: i32,
    y: i32,
    timestamp: u64,
    action_atom: u64,
) -> [i64; 5] {
    [
        source as i64,
        0,
        pack_position(x, y),
        timestamp as i64,
        action_atom as i64,
    ]
}

/// Decoded XdndStatus (target → source reply to XdndPosition).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XdndStatus {
    pub target: u64,
    pub accept: bool,
    /// Target wants another XdndPosition when the pointer leaves `rect`.
    pub want_position: bool,
    /// Rectangle (root coords) inside which no new Position is needed.
    pub rect: (i32, i32, u32, u32),
    pub action_atom: u64,
}

pub fn parse_xdnd_status(data: &[i64; 5]) -> XdndStatus {
    let (x, y) = unpack_position(data[2]);
    let (w, h) = unpack_position(data[3]);
    XdndStatus {
        target: data[0] as u64,
        accept: data[1] & 1 != 0,
        want_position: data[1] & 2 != 0,
        rect: (x, y, w.max(0) as u32, h.max(0) as u32),
        action_atom: data[4] as u64,
    }
}

/// XdndStatus data (we are the target).
pub fn xdnd_status_data(target: u64, accept: bool, action_atom: u64) -> [i64; 5] {
    // want_position=1, empty rect: source sends Position on every move.
    [
        target as i64,
        i64::from(accept) | 2,
        0,
        0,
        action_atom as i64,
    ]
}

/// XdndDrop data: source, reserved, timestamp.
pub fn xdnd_drop_data(source: u64, timestamp: u64) -> [i64; 5] {
    [source as i64, 0, timestamp as i64, 0, 0]
}

/// XdndFinished data: target, success flag, performed action atom.
pub fn xdnd_finished_data(target: u64, success: bool, action_atom: u64) -> [i64; 5] {
    [target as i64, i64::from(success), action_atom as i64, 0, 0]
}

pub fn parse_xdnd_finished(data: &[i64; 5]) -> (u64, bool, u64) {
    (data[0] as u64, data[1] & 1 != 0, data[2] as u64)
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

    #[test]
    fn xdnd_message_codecs() {
        let enter = xdnd_enter_data(0x400001, 5, &[10, 20, 30]);
        let (source, version, types, has_list) = parse_xdnd_enter(&enter);
        assert_eq!(source, 0x400001);
        assert_eq!(version, 5);
        assert_eq!(types, vec![10, 20, 30]);
        assert!(!has_list);
        // More than three types: flag set, first three inline.
        let enter = xdnd_enter_data(7, 9, &[1, 2, 3, 4]);
        let (_, version, types, has_list) = parse_xdnd_enter(&enter);
        assert_eq!(version, XDND_VERSION); // clamped to ours
        assert_eq!(types, vec![1, 2, 3]);
        assert!(has_list);

        for (x, y) in [(0, 0), (500, 100), (1920, 1080), (-5, -12)] {
            assert_eq!(unpack_position(pack_position(x, y)), (x, y));
        }
        let pos = xdnd_position_data(7, 500, 100, 12345, 99);
        assert_eq!(unpack_position(pos[2]), (500, 100));
        assert_eq!((pos[3], pos[4]), (12345, 99));

        let status = parse_xdnd_status(&xdnd_status_data(42, true, 99));
        assert_eq!(status.target, 42);
        assert!(status.accept && status.want_position);
        assert_eq!(status.action_atom, 99);
        let status = parse_xdnd_status(&[42, 0, pack_position(10, 20), pack_position(30, 40), 0]);
        assert!(!status.accept && !status.want_position);
        assert_eq!(status.rect, (10, 20, 30, 40));

        assert_eq!(xdnd_drop_data(7, 555), [7, 0, 555, 0, 0]);
        assert_eq!(
            parse_xdnd_finished(&xdnd_finished_data(42, true, 99)),
            (42, true, 99)
        );
        assert_eq!(
            parse_xdnd_finished(&xdnd_finished_data(42, false, 0)),
            (42, false, 0)
        );
    }
}
