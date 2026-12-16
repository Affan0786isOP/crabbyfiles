//! Wayland `zwlr_layer_shell_v1` (wlr-layer-shell-unstable-v1)
//! research + pure wire-format subset.
//!
//! What this is: typed config, validation, request encoders and
//! event decoders for the layer-shell protocol, built on the
//! existing [`crate::wayland`] codec. It is the piece a Crabby
//! shell panel / taskbar / notification banner / lock surface
//! needs to stop being an `xdg_toplevel` (which the compositor
//! may tile, stack and focus like any app window) and become a
//! desktop layer: anchored to output edges, optionally reserving
//! an exclusive zone other windows avoid, in a defined z-layer.
//!
//! Live bind: [`crate::wayland_client`] now binds the
//! `zwlr_layer_shell_v1` global when advertised (capped at
//! [`MAX_VERSION`], absence recorded for honest fallback) and can
//! create/configure/ack/destroy a real layer surface on a second
//! `wl_surface` (`WaylandWindow::create_layer_surface`). What is
//! **not** done yet: presenting buffers to, or routing input
//! from, that surface, and driving it from the shell binary as
//! the taskbar — see `docs/SHELL_WM_CONTROL.md`. Nothing in this
//! module opens a socket, so every byte stays unit-testable
//! without a compositor — the same split as [`crate::wayland`].
//!
//! Protocol facts (wlr-layer-shell-unstable-v1.xml, interface
//! version 5; v1 core is what most compositors advertise):
//! - `zwlr_layer_shell_v1.get_layer_surface` (opcode 0):
//!   new_id, wl_surface, wl_output-or-null, layer uint, namespace
//!   string. `destroy` (opcode 1) exists since version 3.
//! - Layers: background 0, bottom 1, top 2, overlay 3. Ordinary
//!   windows live between bottom and top; fullscreen between top
//!   and overlay in practice. Same-layer ordering is undefined.
//! - `zwlr_layer_surface_v1` requests, in opcode order:
//!   set_size 0, set_anchor 1, set_exclusive_zone 2, set_margin 3,
//!   set_keyboard_interactivity 4, get_popup 5, ack_configure 6,
//!   destroy 7, set_layer 8 (since v2), set_exclusive_edge 9
//!   (since v5). Events: configure 0 (serial, width, height),
//!   closed 1.
//! - Anchor is a bitfield: top 1, bottom 2, left 4, right 8.
//! - Size 0 on an axis means "compositor assigns", and is only
//!   legal anchored to both opposite edges of that axis.
//! - Exclusive zone: positive = reserve that many px from the
//!   anchored edge (panels); 0 = move me to avoid other surfaces'
//!   zones (notifications); -1 = do not move me, extend to the
//!   anchored edges (wallpaper/lock). Positive is only meaningful
//!   anchored to one edge, or one edge plus both perpendicular
//!   edges; otherwise compositors treat it as 0.
//! - Keyboard interactivity: none 0, exclusive 1, on_demand 2
//!   (on_demand since v4). Exclusive on top/overlay steals focus
//!   from apps — only for lock/launcher surfaces that ask for it.
//! - State is double-buffered: requests apply on `wl_surface.commit`.
//!   No buffer may be attached before the first configure event;
//!   ack_configure(serial) must precede the commit answering it.
//! - There is no permission prompt in the protocol: any client
//!   that can connect can request overlay + exclusive keyboard.
//!   Compositors differ (wlroots/KWin implement it; Mutter does
//!   not expose it to arbitrary clients), so callers must treat a
//!   missing global as "fall back to xdg_toplevel", never fatal.

use crate::wayland::{ArgReader, ArgWriter, Message};

pub const INTERFACE: &str = "zwlr_layer_shell_v1";
pub const SURFACE_INTERFACE: &str = "zwlr_layer_surface_v1";
/// Highest interface version this subset understands.
pub const MAX_VERSION: u32 = 5;

// zwlr_layer_shell_v1 requests.
pub const SHELL_GET_LAYER_SURFACE: u16 = 0;
pub const SHELL_DESTROY: u16 = 1; // since v3
                                  // zwlr_layer_surface_v1 requests.
pub const SURFACE_SET_SIZE: u16 = 0;
pub const SURFACE_SET_ANCHOR: u16 = 1;
pub const SURFACE_SET_EXCLUSIVE_ZONE: u16 = 2;
pub const SURFACE_SET_MARGIN: u16 = 3;
pub const SURFACE_SET_KEYBOARD_INTERACTIVITY: u16 = 4;
pub const SURFACE_GET_POPUP: u16 = 5;
pub const SURFACE_ACK_CONFIGURE: u16 = 6;
pub const SURFACE_DESTROY: u16 = 7;
pub const SURFACE_SET_LAYER: u16 = 8; // since v2
pub const SURFACE_SET_EXCLUSIVE_EDGE: u16 = 9; // since v5
                                               // zwlr_layer_surface_v1 events.
pub const SURFACE_EVENT_CONFIGURE: u16 = 0;
pub const SURFACE_EVENT_CLOSED: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Background,
    Bottom,
    Top,
    Overlay,
}

impl Layer {
    pub fn wire(self) -> u32 {
        match self {
            Layer::Background => 0,
            Layer::Bottom => 1,
            Layer::Top => 2,
            Layer::Overlay => 3,
        }
    }
    pub fn from_wire(v: u32) -> Option<Layer> {
        Some(match v {
            0 => Layer::Background,
            1 => Layer::Bottom,
            2 => Layer::Top,
            3 => Layer::Overlay,
            _ => return None,
        })
    }
    pub fn label(self) -> &'static str {
        match self {
            Layer::Background => "background",
            Layer::Bottom => "bottom",
            Layer::Top => "top",
            Layer::Overlay => "overlay",
        }
    }
}

/// Anchor bitfield (top 1, bottom 2, left 4, right 8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Anchor(pub u32);

impl Anchor {
    pub const NONE: Anchor = Anchor(0);
    pub const TOP: Anchor = Anchor(1);
    pub const BOTTOM: Anchor = Anchor(2);
    pub const LEFT: Anchor = Anchor(4);
    pub const RIGHT: Anchor = Anchor(8);

    pub fn bits(self) -> u32 {
        self.0 & 0xF
    }
    pub fn contains(self, edge: Anchor) -> bool {
        self.bits() & edge.bits() == edge.bits() && edge.bits() != 0
    }
    pub fn horizontal_stretch(self) -> bool {
        self.contains(Anchor::LEFT) && self.contains(Anchor::RIGHT)
    }
    pub fn vertical_stretch(self) -> bool {
        self.contains(Anchor::TOP) && self.contains(Anchor::BOTTOM)
    }
    /// A positive exclusive zone is honoured only anchored to a
    /// single edge, or one edge plus both perpendicular edges
    /// (a full-width panel). Corners / all-edges / unanchored
    /// silently degrade to zone 0 in compositors, so validation
    /// rejects the combination instead of pretending it reserved.
    pub fn exclusive_zone_meaningful(self) -> bool {
        let b = self.bits();
        matches!(b, 1 | 2 | 4 | 8 | 0b1101 | 0b1110 | 0b0111 | 0b1011)
    }
}

impl std::ops::BitOr for Anchor {
    type Output = Anchor;
    fn bitor(self, rhs: Anchor) -> Anchor {
        Anchor(self.bits() | rhs.bits())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyboardInteractivity {
    #[default]
    None,
    Exclusive,
    /// Since interface v4; rejected by [`LayerSurfaceConfig::validate`]
    /// against older bound versions.
    OnDemand,
}

impl KeyboardInteractivity {
    pub fn wire(self) -> u32 {
        match self {
            KeyboardInteractivity::None => 0,
            KeyboardInteractivity::Exclusive => 1,
            KeyboardInteractivity::OnDemand => 2,
        }
    }
    pub fn min_version(self) -> u32 {
        match self {
            KeyboardInteractivity::OnDemand => 4,
            _ => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Margin {
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub left: i32,
}

/// Everything needed to create + configure one layer surface.
/// Presets cover the shell roles Crabby actually plans; they are
/// starting points, not policy — the caller still owns the choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerSurfaceConfig {
    pub layer: Layer,
    /// Compositor-visible purpose string, e.g. "crabby-panel".
    /// Some compositors key rules (blur, layer ordering) off it.
    pub namespace: String,
    pub anchor: Anchor,
    /// 0 on an axis = compositor assigns (needs opposite anchors).
    pub width: u32,
    pub height: u32,
    pub exclusive_zone: i32,
    pub margin: Margin,
    pub keyboard: KeyboardInteractivity,
}

impl LayerSurfaceConfig {
    /// Full-width bottom taskbar reserving its height.
    pub fn taskbar(height: u32) -> Self {
        LayerSurfaceConfig {
            layer: Layer::Top,
            namespace: "crabby-taskbar".into(),
            anchor: Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            width: 0,
            height,
            exclusive_zone: height as i32,
            margin: Margin::default(),
            keyboard: KeyboardInteractivity::None,
        }
    }

    /// Top-right notification stack: floats over windows, moves
    /// to avoid the panel's zone, never takes keyboard focus.
    pub fn notifications(width: u32, height: u32) -> Self {
        LayerSurfaceConfig {
            layer: Layer::Overlay,
            namespace: "crabby-notifications".into(),
            anchor: Anchor::TOP | Anchor::RIGHT,
            width,
            height,
            exclusive_zone: 0,
            margin: Margin {
                top: 12,
                right: 12,
                bottom: 0,
                left: 0,
            },
            keyboard: KeyboardInteractivity::None,
        }
    }

    /// Centred launcher overlay that wants the keyboard.
    pub fn launcher(width: u32, height: u32) -> Self {
        LayerSurfaceConfig {
            layer: Layer::Overlay,
            namespace: "crabby-launcher".into(),
            anchor: Anchor::NONE,
            width,
            height,
            exclusive_zone: -1,
            margin: Margin::default(),
            keyboard: KeyboardInteractivity::Exclusive,
        }
    }

    /// Full-output greeter surface: overlay, all-edge stretch,
    /// zone -1, exclusive keyboard. For a greetd greeter running
    /// on a minimal compositor (e.g. cage) or a layer-shell
    /// greeter session. **Not a session lock**: layer-shell alone
    /// gives no lock guarantee — real locking is
    /// `ext-session-lock-v1` (see `crabby_auth::session_lock`),
    /// and login security comes from greetd/PAM owning the VT,
    /// not from this surface being on the overlay layer.
    pub fn greeter() -> Self {
        LayerSurfaceConfig {
            layer: Layer::Overlay,
            namespace: "crabby-greeter".into(),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            width: 0,
            height: 0,
            exclusive_zone: -1,
            margin: Margin::default(),
            keyboard: KeyboardInteractivity::Exclusive,
        }
    }

    /// Wallpaper: background layer, stretched to the output,
    /// extends under panels (zone -1), no input focus.
    pub fn wallpaper() -> Self {
        LayerSurfaceConfig {
            layer: Layer::Background,
            namespace: "crabby-wallpaper".into(),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            width: 0,
            height: 0,
            exclusive_zone: -1,
            margin: Margin::default(),
            keyboard: KeyboardInteractivity::None,
        }
    }

    /// Reject configs a compositor would protocol-error on (which
    /// disconnects the client) or silently ignore. `version` is
    /// the bound `zwlr_layer_shell_v1` version (1..=5).
    pub fn validate(&self, version: u32) -> Result<(), String> {
        if version == 0 || version > MAX_VERSION {
            return Err(format!(
                "layer-shell version {version} outside 1..={MAX_VERSION}"
            ));
        }
        if self.namespace.is_empty()
            || self.namespace.len() > 128
            || self.namespace.chars().any(|c| c.is_control())
        {
            return Err("namespace must be 1..=128 non-control characters".into());
        }
        if self.width == 0 && !self.anchor.horizontal_stretch() {
            return Err("width 0 requires left+right anchors (protocol error otherwise)".into());
        }
        if self.height == 0 && !self.anchor.vertical_stretch() {
            // e.g. a corner-anchored notification stack must pick
            // a height; flag it here rather than disconnecting.
            return Err("height 0 requires top+bottom anchors (protocol error otherwise)".into());
        }
        if self.width > 16384 || self.height > 16384 {
            return Err("layer surface size is implausible (>16384)".into());
        }
        if self.exclusive_zone < -1 {
            return Err("exclusive_zone below -1 is invalid".into());
        }
        if self.exclusive_zone > 0 && !self.anchor.exclusive_zone_meaningful() {
            return Err(
                "positive exclusive_zone needs one edge, or one edge plus both \
                 perpendicular edges; compositors would silently treat it as 0"
                    .into(),
            );
        }
        if self.keyboard.min_version() > version {
            return Err(format!(
                "keyboard interactivity {:?} needs layer-shell v{}, bound v{version}",
                self.keyboard,
                self.keyboard.min_version()
            ));
        }
        Ok(())
    }
}

// ---------- request encoders (pure) ----------

/// `get_layer_surface(id, surface, output|null, layer, namespace)`.
/// `output: None` lets the compositor choose (usually the most
/// recently interacted output).
pub fn encode_get_layer_surface(
    shell_id: u32,
    new_surface_id: u32,
    wl_surface_id: u32,
    output_id: Option<u32>,
    layer: Layer,
    namespace: &str,
) -> Message {
    let mut w = ArgWriter::new();
    w.new_id(new_surface_id);
    w.object(wl_surface_id);
    w.object(output_id.unwrap_or(0));
    w.uint(layer.wire());
    w.string(Some(namespace));
    Message::new(shell_id, SHELL_GET_LAYER_SURFACE, w.finish())
}

/// The double-buffered state requests for one config, in the order
/// they must be sent before the initial `wl_surface.commit`
/// (which the caller sends; commit is a wl_surface request, not
/// layer-shell). Margin/keyboard are only sent when non-default.
pub fn encode_configure_requests(surface_id: u32, cfg: &LayerSurfaceConfig) -> Vec<Message> {
    let mut out = Vec::new();
    let mut w = ArgWriter::new();
    w.uint(cfg.width);
    w.uint(cfg.height);
    out.push(Message::new(surface_id, SURFACE_SET_SIZE, w.finish()));
    let mut w = ArgWriter::new();
    w.uint(cfg.anchor.bits());
    out.push(Message::new(surface_id, SURFACE_SET_ANCHOR, w.finish()));
    let mut w = ArgWriter::new();
    w.int(cfg.exclusive_zone);
    out.push(Message::new(
        surface_id,
        SURFACE_SET_EXCLUSIVE_ZONE,
        w.finish(),
    ));
    if cfg.margin != Margin::default() {
        let mut w = ArgWriter::new();
        w.int(cfg.margin.top);
        w.int(cfg.margin.right);
        w.int(cfg.margin.bottom);
        w.int(cfg.margin.left);
        out.push(Message::new(surface_id, SURFACE_SET_MARGIN, w.finish()));
    }
    if cfg.keyboard != KeyboardInteractivity::None {
        let mut w = ArgWriter::new();
        w.uint(cfg.keyboard.wire());
        out.push(Message::new(
            surface_id,
            SURFACE_SET_KEYBOARD_INTERACTIVITY,
            w.finish(),
        ));
    }
    out
}

pub fn encode_ack_configure(surface_id: u32, serial: u32) -> Message {
    let mut w = ArgWriter::new();
    w.uint(serial);
    Message::new(surface_id, SURFACE_ACK_CONFIGURE, w.finish())
}

pub fn encode_destroy_surface(surface_id: u32) -> Message {
    Message::new(surface_id, SURFACE_DESTROY, Vec::new())
}

/// `set_layer` (since v2). Errors instead of emitting a request
/// an older compositor would protocol-error on.
pub fn encode_set_layer(surface_id: u32, layer: Layer, version: u32) -> Result<Message, String> {
    if version < 2 {
        return Err(format!("set_layer needs layer-shell v2, bound v{version}"));
    }
    let mut w = ArgWriter::new();
    w.uint(layer.wire());
    Ok(Message::new(surface_id, SURFACE_SET_LAYER, w.finish()))
}

// ---------- event decoding + lifecycle ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerEvent {
    Configure {
        serial: u32,
        width: u32,
        height: u32,
    },
    Closed,
}

/// Decode one event addressed to `surface_id`; `None` for other
/// objects/opcodes or truncated payloads (never panics).
pub fn decode_event(msg: &Message, surface_id: u32) -> Option<LayerEvent> {
    if msg.object_id != surface_id {
        return None;
    }
    match msg.opcode {
        SURFACE_EVENT_CONFIGURE => {
            let mut r = ArgReader::new(&msg.payload);
            Some(LayerEvent::Configure {
                serial: r.uint()?,
                width: r.uint()?,
                height: r.uint()?,
            })
        }
        SURFACE_EVENT_CLOSED => Some(LayerEvent::Closed),
        _ => None,
    }
}

/// Client-side lifecycle guard: no buffer before first configure,
/// ack before the answering commit, nothing after closed. The
/// future live backend drives this; today it is tested logic the
/// backend must not reimplement ad hoc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerState {
    AwaitingConfigure,
    Configured { width: u32, height: u32 },
    Closed,
}

#[derive(Clone, Debug)]
pub struct LayerLifecycle {
    pub state: LayerState,
    pending_serial: Option<u32>,
    acked_serial: Option<u32>,
}

impl Default for LayerLifecycle {
    fn default() -> Self {
        LayerLifecycle {
            state: LayerState::AwaitingConfigure,
            pending_serial: None,
            acked_serial: None,
        }
    }
}

impl LayerLifecycle {
    pub fn on_event(&mut self, ev: LayerEvent) {
        match ev {
            LayerEvent::Configure {
                serial,
                width,
                height,
            } => {
                if self.state != LayerState::Closed {
                    self.state = LayerState::Configured { width, height };
                    self.pending_serial = Some(serial);
                }
            }
            LayerEvent::Closed => {
                self.state = LayerState::Closed;
                self.pending_serial = None;
            }
        }
    }

    /// Serial to ack before committing, if a configure is unacked.
    /// Only the last configure needs acking.
    pub fn ack_due(&self) -> Option<u32> {
        self.pending_serial
            .filter(|s| Some(*s) != self.acked_serial)
    }

    pub fn mark_acked(&mut self, serial: u32) {
        self.acked_serial = Some(serial);
        if self.pending_serial == Some(serial) {
            self.pending_serial = None;
        }
    }

    /// May the caller attach a buffer + commit now?
    pub fn may_commit_buffer(&self) -> Result<(), String> {
        match self.state {
            LayerState::AwaitingConfigure => {
                Err("no buffer before first layer_surface.configure".into())
            }
            LayerState::Closed => Err("layer surface is closed; destroy it".into()),
            LayerState::Configured { .. } => {
                if self.ack_due().is_some() {
                    Err("ack_configure(serial) must precede the answering commit".into())
                } else {
                    Ok(())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(msg: &Message) -> Vec<u32> {
        msg.payload
            .chunks_exact(4)
            .map(|c| u32::from_ne_bytes(c.try_into().unwrap()))
            .collect()
    }

    #[test]
    fn presets_validate() {
        assert!(LayerSurfaceConfig::taskbar(48).validate(1).is_ok());
        assert!(LayerSurfaceConfig::launcher(640, 480).validate(1).is_ok());
        assert!(LayerSurfaceConfig::wallpaper().validate(1).is_ok());
        assert!(LayerSurfaceConfig::notifications(360, 600)
            .validate(1)
            .is_ok());
        let greeter = LayerSurfaceConfig::greeter();
        assert!(greeter.validate(1).is_ok());
        assert_eq!(greeter.layer, Layer::Overlay);
        assert_eq!(greeter.keyboard, KeyboardInteractivity::Exclusive);
        assert_eq!(greeter.exclusive_zone, -1);
        // Corner-anchored stack with height 0 would be a protocol
        // error; the validator says so instead of the compositor
        // disconnecting us.
        assert!(LayerSurfaceConfig::notifications(360, 0)
            .validate(1)
            .is_err());
    }

    #[test]
    fn validation_rejects_silent_or_fatal_configs() {
        let mut c = LayerSurfaceConfig::taskbar(48);
        c.anchor = Anchor::BOTTOM; // width 0, no stretch
        assert!(c.validate(1).unwrap_err().contains("left+right"));
        let mut c = LayerSurfaceConfig::launcher(100, 100);
        c.exclusive_zone = 40; // unanchored: compositor would ignore
        assert!(c.validate(1).unwrap_err().contains("exclusive_zone"));
        let mut c = LayerSurfaceConfig::launcher(100, 100);
        c.keyboard = KeyboardInteractivity::OnDemand;
        assert!(c.validate(3).is_err(), "on_demand needs v4");
        assert!(c.validate(4).is_ok());
        assert!(LayerSurfaceConfig::taskbar(48).validate(0).is_err());
        assert!(LayerSurfaceConfig::taskbar(48).validate(6).is_err());
    }

    #[test]
    fn get_layer_surface_wire_format() {
        let msg = encode_get_layer_surface(7, 8, 9, None, Layer::Top, "crabby-taskbar");
        assert_eq!(msg.object_id, 7);
        assert_eq!(msg.opcode, SHELL_GET_LAYER_SURFACE);
        // new_id, surface, output=null, layer=top, string len incl NUL
        assert_eq!(words(&msg)[..5], [8, 9, 0, 2, 15]);
        let bytes = msg.to_bytes();
        assert_eq!(bytes.len() % 4, 0);
        let (decoded, consumed) = crate::wayland::decode_message(&bytes).unwrap();
        assert_eq!(consumed, bytes.len());
        assert_eq!(decoded, msg);
    }

    #[test]
    fn configure_requests_order_and_values() {
        let cfg = LayerSurfaceConfig::taskbar(48);
        let reqs = encode_configure_requests(8, &cfg);
        let ops: Vec<u16> = reqs.iter().map(|m| m.opcode).collect();
        assert_eq!(
            ops,
            vec![
                SURFACE_SET_SIZE,
                SURFACE_SET_ANCHOR,
                SURFACE_SET_EXCLUSIVE_ZONE
            ]
        );
        assert_eq!(words(&reqs[0]), vec![0, 48]);
        assert_eq!(words(&reqs[1]), vec![Anchor::BOTTOM.bits() | 4 | 8]);
        assert_eq!(words(&reqs[2]), vec![48]);
        // Launcher adds keyboard request; notifications add margin.
        let reqs = encode_configure_requests(8, &LayerSurfaceConfig::launcher(640, 480));
        assert_eq!(
            reqs.last().unwrap().opcode,
            SURFACE_SET_KEYBOARD_INTERACTIVITY
        );
        let reqs = encode_configure_requests(8, &LayerSurfaceConfig::notifications(360, 600));
        assert!(reqs
            .iter()
            .any(|m| m.opcode == SURFACE_SET_MARGIN && words(m) == vec![12, 12, 0, 0]));
    }

    #[test]
    fn version_gated_requests() {
        assert!(encode_set_layer(8, Layer::Overlay, 1).is_err());
        let m = encode_set_layer(8, Layer::Overlay, 2).unwrap();
        assert_eq!((m.opcode, words(&m)), (SURFACE_SET_LAYER, vec![3]));
        assert_eq!(Layer::from_wire(3), Some(Layer::Overlay));
        assert_eq!(Layer::from_wire(4), None);
    }

    #[test]
    fn lifecycle_ack_before_commit() {
        let mut lc = LayerLifecycle::default();
        assert!(lc.may_commit_buffer().is_err(), "buffer before configure");
        lc.on_event(LayerEvent::Configure {
            serial: 41,
            width: 1920,
            height: 48,
        });
        assert_eq!(lc.ack_due(), Some(41));
        assert!(lc.may_commit_buffer().is_err(), "unacked configure");
        // A newer configure supersedes: only the last serial acks.
        lc.on_event(LayerEvent::Configure {
            serial: 42,
            width: 1920,
            height: 52,
        });
        assert_eq!(lc.ack_due(), Some(42));
        let ack = encode_ack_configure(8, lc.ack_due().unwrap());
        assert_eq!((ack.opcode, words(&ack)), (SURFACE_ACK_CONFIGURE, vec![42]));
        lc.mark_acked(42);
        assert!(lc.may_commit_buffer().is_ok());
        lc.on_event(LayerEvent::Closed);
        assert!(lc.may_commit_buffer().is_err());
    }

    #[test]
    fn decode_events_defensively() {
        let mut w = ArgWriter::new();
        w.uint(9);
        w.uint(800);
        w.uint(600);
        let msg = Message::new(8, SURFACE_EVENT_CONFIGURE, w.finish());
        assert_eq!(
            decode_event(&msg, 8),
            Some(LayerEvent::Configure {
                serial: 9,
                width: 800,
                height: 600
            })
        );
        assert_eq!(decode_event(&msg, 99), None, "other object");
        let truncated = Message::new(8, SURFACE_EVENT_CONFIGURE, vec![1, 0]);
        assert_eq!(decode_event(&truncated, 8), None);
        let closed = Message::new(8, SURFACE_EVENT_CLOSED, Vec::new());
        assert_eq!(decode_event(&closed, 8), Some(LayerEvent::Closed));
    }
}
