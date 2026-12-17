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

// ---- Drag-out capability / start outcome ----------------------------------
//
// `start_file_drag` used to return a bare `bool`, so the app reported
// every failure -- empty selection, button already released, pointer
// grab refused, compositor without a data device, backend with no
// drag source at all -- as "not supported on this platform". These
// types keep the three cases apart so the UI (and tests) can say
// which one actually happened. Only `Unsupported` means the protocol
// is unavailable; `Rejected` means it exists but this attempt could
// not start, and retrying with the button held may work.

/// Protocol a backend uses to drag files out to other applications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragProtocol {
    /// XDND (X11, incl. XWayland).
    Xdnd,
    /// `wl_data_device.start_drag` (native Wayland).
    WaylandDataDevice,
    /// `NSDraggingSession` (macOS).
    NsDraggingSession,
    /// OLE `DoDragDrop` with an `IDropSource`/`IDataObject`
    /// (Windows; `CF_HDROP` + `FileGroupDescriptorW`).
    OleDoDragDrop,
}

impl DragProtocol {
    pub fn label(self) -> &'static str {
        match self {
            DragProtocol::Xdnd => "XDND",
            DragProtocol::WaylandDataDevice => "wl_data_device",
            DragProtocol::NsDraggingSession => "NSDraggingSession",
            DragProtocol::OleDoDragDrop => "OLE DoDragDrop",
        }
    }
}

/// Whether this backend/session can drag files out at all, and with
/// which actions. Queried before a drag starts so callers never have
/// to guess from a failed attempt. `actions` is what we offer the
/// target; today every backend offers Copy only (a Move drop would
/// oblige the source to delete the originals, which we do not do).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragOutSupport {
    Supported {
        protocol: DragProtocol,
        actions: &'static [DropAction],
    },
    Unsupported {
        reason: &'static str,
    },
}

impl DragOutSupport {
    pub fn is_supported(&self) -> bool {
        matches!(self, DragOutSupport::Supported { .. })
    }
    pub fn protocol(&self) -> Option<DragProtocol> {
        match self {
            DragOutSupport::Supported { protocol, .. } => Some(*protocol),
            DragOutSupport::Unsupported { .. } => None,
        }
    }
    /// One-line honest description, for status text and diagnostics.
    pub fn describe(&self) -> String {
        match self {
            DragOutSupport::Supported { protocol, actions } => {
                let names: Vec<String> = actions.iter().map(|a| format!("{a:?}")).collect();
                format!("drag-out via {} ({})", protocol.label(), names.join(", "))
            }
            DragOutSupport::Unsupported { reason } => {
                format!("drag-out unsupported: {reason}")
            }
        }
    }
}

/// Outcome of one `start_file_drag` attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragStartOutcome {
    /// The platform took the drag over; completion arrives as
    /// `Event::DragFinished` (the X11 and Windows backends run
    /// modally, so their `DragFinished` is already queued when
    /// this returns).
    Started { protocol: DragProtocol },
    /// No drag-out protocol is available in this backend/session.
    Unsupported { reason: &'static str },
    /// The protocol exists but this attempt could not start
    /// (nothing to drag, button released, grab/serial refused...).
    Rejected { reason: &'static str },
}

impl DragStartOutcome {
    pub fn started(&self) -> bool {
        matches!(self, DragStartOutcome::Started { .. })
    }
    pub fn is_unsupported(&self) -> bool {
        matches!(self, DragStartOutcome::Unsupported { .. })
    }
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            DragStartOutcome::Started { .. } => None,
            DragStartOutcome::Unsupported { reason } | DragStartOutcome::Rejected { reason } => {
                Some(reason)
            }
        }
    }
}

// ---- Wayland data-device drag source model --------------------------------
//
// `wl_data_source` events for a drag (wl_data_device v1-v3):
// `target(mime?)` as the pointer crosses targets, `action(bits)` and
// `dnd_drop_performed` / `dnd_finished` from v3, `send(mime, fd)`
// when a target actually takes the data, and `cancelled` when the
// source dies. Pre-v3 compositors have no drop_performed/finished:
// a successful drop is reported as `cancelled` after `send`, so
// "cancelled" alone does not mean the user cancelled. This model
// resolves exactly one accepted/rejected verdict per drag and
// rejects out-of-order events instead of double-reporting.

/// `wl_data_device_manager.dnd_action` bits.
pub const WAYLAND_ACTION_COPY: u32 = 1;
pub const WAYLAND_ACTION_MOVE: u32 = 2;
pub const WAYLAND_ACTION_ASK: u32 = 4;

/// Encode offered actions as `wl_data_source.set_actions` bits.
/// Link/Private have no Wayland equivalent and contribute nothing.
pub fn wayland_action_bits(actions: &[DropAction]) -> u32 {
    actions.iter().fold(0, |bits, action| {
        bits | match action {
            DropAction::Copy => WAYLAND_ACTION_COPY,
            DropAction::Move => WAYLAND_ACTION_MOVE,
            DropAction::Ask => WAYLAND_ACTION_ASK,
            DropAction::Link | DropAction::Private => 0,
        }
    })
}

/// Decode a single-action bitmask (`wl_data_source.action` /
/// `wl_data_offer.action` carry exactly one action, or 0 for none).
/// Zero, multi-bit and unknown values decode to `None`.
pub fn wayland_action_from_bits(bits: u32) -> Option<DropAction> {
    match bits {
        WAYLAND_ACTION_COPY => Some(DropAction::Copy),
        WAYLAND_ACTION_MOVE => Some(DropAction::Move),
        WAYLAND_ACTION_ASK => Some(DropAction::Ask),
        _ => None,
    }
}

/// The action a target should pick: its preferred action when both
/// sides allow it, else Copy, then Move, then Ask from the
/// intersection of source-offered and target-accepted bits.
pub fn negotiate_wayland_action(
    source_bits: u32,
    target_bits: u32,
    preferred_bits: u32,
) -> Option<DropAction> {
    let both = source_bits & target_bits;
    if let Some(preferred) = wayland_action_from_bits(preferred_bits) {
        if both & preferred_bits != 0 {
            return Some(preferred);
        }
    }
    [WAYLAND_ACTION_COPY, WAYLAND_ACTION_MOVE, WAYLAND_ACTION_ASK]
        .into_iter()
        .find(|bit| both & bit != 0)
        .and_then(wayland_action_from_bits)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaylandDragPhase {
    /// Source created, no target has accepted a mime yet.
    Offered,
    /// A target accepted a mime (pointer over a willing target).
    Targeted,
    /// `dnd_drop_performed`: dropped; target is finishing.
    DropPerformed,
    /// `dnd_finished`: target completed the drop.
    Finished,
    /// `cancelled`: source invalidated (see verdict rules above).
    Cancelled,
}

/// State of one outgoing Wayland drag. Feed it `wl_data_source`
/// events; the terminal events return the single verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaylandDragSource {
    phase: WaylandDragPhase,
    target_mime: Option<String>,
    action: Option<DropAction>,
    sent: bool,
}

impl Default for WaylandDragSource {
    fn default() -> Self {
        Self::new()
    }
}

impl WaylandDragSource {
    pub fn new() -> Self {
        Self {
            phase: WaylandDragPhase::Offered,
            target_mime: None,
            action: None,
            sent: false,
        }
    }
    pub fn phase(&self) -> WaylandDragPhase {
        self.phase
    }
    pub fn target_mime(&self) -> Option<&str> {
        self.target_mime.as_deref()
    }
    pub fn action(&self) -> Option<DropAction> {
        self.action
    }
    /// Whether a target has actually requested the payload (`send`).
    pub fn sent(&self) -> bool {
        self.sent
    }
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.phase,
            WaylandDragPhase::Finished | WaylandDragPhase::Cancelled
        )
    }
    /// `target(mime)`: `Some` = willing target, `None` = none.
    /// Ignored (returns false) once dropped or terminal.
    pub fn on_target(&mut self, mime: Option<&str>) -> bool {
        if !matches!(
            self.phase,
            WaylandDragPhase::Offered | WaylandDragPhase::Targeted
        ) {
            return false;
        }
        self.target_mime = mime.map(str::to_owned);
        self.phase = if mime.is_some() {
            WaylandDragPhase::Targeted
        } else {
            WaylandDragPhase::Offered
        };
        true
    }
    /// `action(bits)` (v3): the action the target will perform.
    pub fn on_action(&mut self, bits: u32) -> bool {
        if self.is_terminal() || self.phase == WaylandDragPhase::DropPerformed {
            return false;
        }
        self.action = wayland_action_from_bits(bits);
        true
    }
    /// `send(mime, fd)`: a target took the payload. Valid before
    /// and after `dnd_drop_performed` (targets receive after drop).
    pub fn on_send(&mut self) -> bool {
        if self.is_terminal() {
            return false;
        }
        self.sent = true;
        true
    }
    /// `dnd_drop_performed` (v3). Not yet a verdict: the target may
    /// still fail, which arrives as `cancelled` instead of
    /// `dnd_finished`.
    pub fn on_drop_performed(&mut self) -> bool {
        if !matches!(
            self.phase,
            WaylandDragPhase::Offered | WaylandDragPhase::Targeted
        ) {
            return false;
        }
        self.phase = WaylandDragPhase::DropPerformed;
        true
    }
    /// `dnd_finished` (v3): the drop completed. Returns the verdict,
    /// or `None` if a verdict was already given.
    pub fn on_finished(&mut self) -> Option<bool> {
        if self.is_terminal() {
            return None;
        }
        self.phase = WaylandDragPhase::Finished;
        Some(true)
    }
    /// `cancelled`: accepted only when the payload was already
    /// delivered (`send` seen, the pre-v3 success signal) or the
    /// drop was performed; otherwise the drag truly was cancelled
    /// or rejected. Returns the verdict once.
    pub fn on_cancelled(&mut self) -> Option<bool> {
        if self.is_terminal() {
            return None;
        }
        let accepted = self.sent || self.phase == WaylandDragPhase::DropPerformed;
        self.phase = WaylandDragPhase::Cancelled;
        Some(accepted)
    }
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
    #[test]
    fn drag_out_support_and_outcome() {
        let supported = DragOutSupport::Supported {
            protocol: DragProtocol::Xdnd,
            actions: &OFFERED_ACTIONS,
        };
        assert!(supported.is_supported());
        assert_eq!(supported.protocol(), Some(DragProtocol::Xdnd));
        assert_eq!(supported.describe(), "drag-out via XDND (Copy)");
        let unsupported = DragOutSupport::Unsupported {
            reason: "no wl_data_device",
        };
        assert!(!unsupported.is_supported());
        assert_eq!(unsupported.protocol(), None);
        assert!(unsupported.describe().contains("no wl_data_device"));

        let started = DragStartOutcome::Started {
            protocol: DragProtocol::WaylandDataDevice,
        };
        assert!(started.started() && !started.is_unsupported());
        assert_eq!(started.reason(), None);
        // Rejected (retryable) must not read as unsupported.
        let rejected = DragStartOutcome::Rejected {
            reason: "button already released",
        };
        assert!(!rejected.started() && !rejected.is_unsupported());
        assert_eq!(rejected.reason(), Some("button already released"));
        assert!(DragStartOutcome::Unsupported { reason: "x" }.is_unsupported());
    }

    #[test]
    fn wayland_action_bits_and_negotiation() {
        assert_eq!(wayland_action_bits(&OFFERED_ACTIONS), WAYLAND_ACTION_COPY);
        assert_eq!(
            wayland_action_bits(&[DropAction::Copy, DropAction::Move, DropAction::Link]),
            WAYLAND_ACTION_COPY | WAYLAND_ACTION_MOVE
        );
        assert_eq!(wayland_action_bits(&[DropAction::Private]), 0);
        assert_eq!(
            wayland_action_from_bits(WAYLAND_ACTION_ASK),
            Some(DropAction::Ask)
        );
        assert_eq!(wayland_action_from_bits(0), None);
        assert_eq!(
            wayland_action_from_bits(WAYLAND_ACTION_COPY | WAYLAND_ACTION_MOVE),
            None
        );
        assert_eq!(wayland_action_from_bits(8), None);

        let both = WAYLAND_ACTION_COPY | WAYLAND_ACTION_MOVE;
        // Preferred wins when both sides allow it...
        assert_eq!(
            negotiate_wayland_action(both, both, WAYLAND_ACTION_MOVE),
            Some(DropAction::Move)
        );
        // ...but not when the source never offered it.
        assert_eq!(
            negotiate_wayland_action(WAYLAND_ACTION_COPY, both, WAYLAND_ACTION_MOVE),
            Some(DropAction::Copy)
        );
        assert_eq!(
            negotiate_wayland_action(WAYLAND_ACTION_MOVE, WAYLAND_ACTION_COPY, 0),
            None
        );
        assert_eq!(negotiate_wayland_action(0, both, 0), None);
    }

    #[test]
    fn wayland_drag_source_verdicts() {
        // Happy path v3: target -> action -> drop -> send -> finished.
        let mut drag = WaylandDragSource::new();
        assert_eq!(drag.phase(), WaylandDragPhase::Offered);
        assert!(drag.on_target(Some("text/uri-list")));
        assert_eq!(drag.target_mime(), Some("text/uri-list"));
        assert!(drag.on_action(WAYLAND_ACTION_COPY));
        assert_eq!(drag.action(), Some(DropAction::Copy));
        assert!(drag.on_drop_performed());
        assert!(!drag.on_drop_performed()); // not twice
        assert!(!drag.on_target(None)); // too late to retarget
        assert!(drag.on_send());
        assert_eq!(drag.on_finished(), Some(true));
        assert!(drag.is_terminal());
        assert_eq!(drag.on_cancelled(), None); // single verdict

        // Pointer leaves every target, then cancelled: not accepted.
        let mut drag = WaylandDragSource::new();
        assert!(drag.on_target(Some("text/uri-list")));
        assert!(drag.on_target(None));
        assert_eq!(drag.phase(), WaylandDragPhase::Offered);
        assert_eq!(drag.on_cancelled(), Some(false));
        assert_eq!(drag.on_finished(), None);

        // Pre-v3 compositor: no drop_performed/finished; a taken
        // drop is send-then-cancelled and must read as accepted.
        let mut drag = WaylandDragSource::new();
        assert!(drag.on_target(Some("text/uri-list")));
        assert!(drag.on_send());
        assert!(drag.sent());
        assert_eq!(drag.on_cancelled(), Some(true));

        // Drop performed but target then fails (cancelled, no send):
        // the drop happened, so accepted; action is frozen by then.
        let mut drag = WaylandDragSource::new();
        assert!(drag.on_drop_performed());
        assert!(!drag.on_action(WAYLAND_ACTION_MOVE));
        assert_eq!(drag.on_cancelled(), Some(true));
    }
}
