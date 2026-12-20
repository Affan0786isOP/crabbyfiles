//! Internal drag-and-drop semantics: which effect a drop performs
//! (Explorer modifier rules), whether a drop is legal at all, and
//! the pure geometry/timing helpers a drag needs (edge
//! auto-scroll, spring-loaded folder hover).
//!
//! This is the decision layer only — no I/O, no painting. The app
//! resolves the destination folder under the pointer, asks
//! [`plan_drop`] what would happen, paints the effect badge from
//! the answer, and on release executes the plan through the normal
//! operation queue (copy/move) or link creation. External drags
//! (XDND/Wayland/OLE/NSDragging) live in the platform crate; the
//! effect rules here are shared so an internal drop and a drop
//! from another file manager behave the same.

use std::path::{Component, Path, PathBuf};

/// What a drop does with the dragged items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropEffect {
    Copy,
    Move,
    /// Create symbolic links (Windows: shortcuts) in the target.
    Link,
    /// No legal drop here (Escape, or every source rejected).
    None,
}

impl DropEffect {
    pub fn label(self) -> &'static str {
        match self {
            DropEffect::Copy => "Copy",
            DropEffect::Move => "Move",
            DropEffect::Link => "Link",
            DropEffect::None => "No drop",
        }
    }
    /// Badge glyph shown on the drag ghost, Explorer-style.
    pub fn badge(self) -> &'static str {
        match self {
            DropEffect::Copy => "+",
            DropEffect::Move => "",
            DropEffect::Link => "↗",
            DropEffect::None => "⊘",
        }
    }
}

/// Modifier state during a drag, decoupled from any platform type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DragModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Command on macOS (the primary modifier there).
    pub meta: bool,
}

/// Explorer effect rules:
///
/// - Alt (or Ctrl+Shift) -> link, on every platform.
/// - Ctrl (Command on macOS) -> copy.
/// - Shift -> move.
/// - No modifier -> move within one volume, copy across volumes
///   (dragging to a USB stick copies; dragging within a disk
///   moves). `same_volume` is the caller's volume identity check;
///   when unknown, pass `false` (copy is the non-destructive
///   default).
pub fn resolve_drop_effect(mods: DragModifiers, same_volume: bool) -> DropEffect {
    if mods.alt || (mods.ctrl && mods.shift) {
        DropEffect::Link
    } else if mods.ctrl || mods.meta {
        DropEffect::Copy
    } else if mods.shift {
        DropEffect::Move
    } else if same_volume {
        DropEffect::Move
    } else {
        DropEffect::Copy
    }
}

/// Volume identity key for the same-volume default: the Windows
/// drive/UNC share, or the Unix root. This is deliberately coarse
/// (two mounts under `/` look like one volume) — callers with a
/// real device id should compare those and pass the result to
/// [`resolve_drop_effect`] directly. Coarse-but-copy is safe:
/// [`volume_key`] equality only ever upgrades copy to move when
/// the roots genuinely match.
pub fn volume_key(path: &Path) -> String {
    let raw = path.display().to_string();
    if let Some(rest) = raw.strip_prefix("\\\\") {
        // \\server\share\... -> \\server\share
        let mut parts = rest.split('\\').filter(|p| !p.is_empty());
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        return format!("\\\\{server}\\{share}").to_ascii_lowercase();
    }
    let b = raw.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return format!("{}:", (b[0] as char).to_ascii_uppercase());
    }
    match path.components().next() {
        Some(Component::RootDir) => "/".to_string(),
        Some(Component::Prefix(p)) => p.as_os_str().to_string_lossy().into_owned(),
        _ => String::new(),
    }
}

pub fn same_volume(a: &Path, b: &Path) -> bool {
    let (ka, kb) = (volume_key(a), volume_key(b));
    !ka.is_empty() && ka == kb
}

/// Why one source was left out of a drop plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReject {
    /// Dropping a folder into itself or its own descendant.
    IntoItself,
    /// Move/link whose destination is the source's current folder
    /// (a no-op Explorer refuses with a no-drop cursor).
    SameFolder,
    /// Another dragged item already covers this one (a folder and
    /// a file inside it were both selected).
    CoveredByParent,
    /// Source has no file name (a root) — cannot be placed.
    NoFileName,
    /// Destination is one of the dragged items itself.
    DestinationIsSource,
}

impl DropReject {
    pub fn describe(self) -> &'static str {
        match self {
            DropReject::IntoItself => "cannot drop a folder into itself",
            DropReject::SameFolder => "already in this folder",
            DropReject::CoveredByParent => "already included via its parent folder",
            DropReject::NoFileName => "cannot drop a root folder",
            DropReject::DestinationIsSource => "cannot drop onto itself",
        }
    }
}

/// A validated drop: execute `sources` into `dest_dir` with
/// `effect`; `rejected` explains every source left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropPlan {
    pub effect: DropEffect,
    pub dest_dir: PathBuf,
    pub sources: Vec<PathBuf>,
    pub rejected: Vec<(PathBuf, DropReject)>,
}

impl DropPlan {
    pub fn is_legal(&self) -> bool {
        self.effect != DropEffect::None && !self.sources.is_empty()
    }
    /// One-line status/ghost text: "Move 3 items to Documents".
    pub fn describe(&self) -> String {
        // Split on both separators: a Windows path described on
        // Unix (and vice versa) still shows just the folder name.
        let base_name = |path: &Path| {
            let raw = path.display().to_string();
            let trimmed = raw.trim_end_matches(['/', '\\']);
            trimmed
                .rsplit(['/', '\\'])
                .next()
                .filter(|n| !n.is_empty())
                .unwrap_or(&raw)
                .to_string()
        };
        let dest = base_name(&self.dest_dir);
        match self.sources.len() {
            0 => format!("Cannot drop here"),
            1 => {
                let name = base_name(&self.sources[0]);
                format!("{} {name} to {dest}", self.effect.label())
            }
            n => format!("{} {n} items to {dest}", self.effect.label()),
        }
    }
}

/// Validate a drop of `sources` onto `dest_dir` under `mods`.
/// Pure path logic: existence/type checks are the caller's (the
/// app only offers directory destinations; the operation queue
/// re-validates at execution).
///
/// Copying into the same folder is legal (Explorer makes
/// "name - Copy"); moving or linking there is a no-op and is
/// rejected per-source so a mixed selection still drops the rest.
pub fn plan_drop(sources: &[PathBuf], dest_dir: &Path, mods: DragModifiers) -> DropPlan {
    // Same-volume is judged per source for the default, but a drop
    // has one effect: if any source is cross-volume the default
    // is copy (Explorer picks per-drag, and copy never destroys).
    let all_same_volume = !sources.is_empty() && sources.iter().all(|s| same_volume(s, dest_dir));
    let effect = resolve_drop_effect(mods, all_same_volume);
    plan_drop_with_effect(sources, dest_dir, effect)
}

/// Validate a drop whose effect is already decided (negotiated
/// with an external source, or forced by the caller).
pub fn plan_drop_with_effect(sources: &[PathBuf], dest_dir: &Path, effect: DropEffect) -> DropPlan {
    plan_drop_validated(sources, dest_dir, effect, effect)
}

fn plan_drop_validated(
    sources: &[PathBuf],
    dest_dir: &Path,
    effect: DropEffect,
    validation_effect: DropEffect,
) -> DropPlan {
    let mut plan = DropPlan {
        effect,
        dest_dir: dest_dir.to_path_buf(),
        sources: Vec::new(),
        rejected: Vec::new(),
    };
    // Dedupe, preserving order, in O(n): a drop can carry
    // thousands of paths and the old contains-scan was O(n^2).
    let mut unique: Vec<PathBuf> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for s in sources {
        if seen.insert(s.clone()) {
            unique.push(s.clone());
        }
    }
    for src in &unique {
        let reject = if src.file_name().is_none() {
            Some(DropReject::NoFileName)
        } else if src.as_path() == dest_dir {
            Some(DropReject::DestinationIsSource)
        } else if dest_dir.starts_with(src) {
            // dest is inside src (src itself handled above).
            Some(DropReject::IntoItself)
        } else if src
            .ancestors()
            .skip(1)
            .any(|ancestor| seen.contains(ancestor))
        {
            // O(depth) hash lookups instead of an O(n) scan per
            // source: a 10k-file drop stays linear-ish.
            Some(DropReject::CoveredByParent)
        } else if validation_effect != DropEffect::Copy && src.parent() == Some(dest_dir) {
            Some(DropReject::SameFolder)
        } else {
            None
        };
        match reject {
            Some(reason) => plan.rejected.push((src.clone(), reason)),
            None => plan.sources.push(src.clone()),
        }
    }
    if plan.sources.is_empty() {
        plan.effect = DropEffect::None;
    }
    plan
}

// ---------------------------------------------------------------------------
// External drops: the negotiated action.
//
// An internal drag decides its effect from modifiers alone. An
// external drag negotiates: the source offers a set of actions
// (XDND XdndActionList, Wayland source actions, OLE allowed
// effects, NSDragOperation mask) and suggests one (the action in
// XdndPosition, the compositor's chosen wl_data_offer action, the
// OLE key state, Finder's operation mask). The destination must
// pick from what was offered — performing Move when only Copy was
// offered breaks the source's bookkeeping — and must report the
// performed action back (XdndFinished, wl_data_offer.finish,
// DoDragDrop's effect out-param).
//
// Move also splits by protocol: under XDND and Wayland the
// *source* deletes the originals after a successful Move drop, so
// the destination executes a copy and reports Move. Under OLE and
// NSDragging the *destination* performs the move itself.
// Executing a move job under XDND/Wayland would race the source's
// deletion; executing only a copy under OLE/macOS would leave the
// originals behind. `ExternalDropPlan` keeps the performed action
// and the execution effect apart so neither mistake is possible.
// ---------------------------------------------------------------------------

/// Set of actions an external drag source offers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DropActionMask(pub u32);

impl DropActionMask {
    pub const COPY: u32 = 1;
    pub const MOVE: u32 = 2;
    pub const LINK: u32 = 4;
    pub const ASK: u32 = 8;
    pub const PRIVATE: u32 = 16;

    pub fn new(bits: u32) -> Self {
        Self(bits & (Self::COPY | Self::MOVE | Self::LINK | Self::ASK | Self::PRIVATE))
    }
    pub fn copy_only() -> Self {
        Self(Self::COPY)
    }
    pub fn contains(self, effect: DropEffect) -> bool {
        let bit = match effect {
            DropEffect::Copy => Self::COPY,
            DropEffect::Move => Self::MOVE,
            DropEffect::Link => Self::LINK,
            DropEffect::None => return false,
        };
        self.0 & bit != 0
    }
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
    /// OLE `DROPEFFECT_*` allowed-effects / performed-effect bits
    /// (copy 1, move 2, link 4; scroll 0x8000_0000 is not an action).
    pub fn from_ole_dropeffect(bits: u32) -> Self {
        Self::new(bits & 0x7)
    }
    pub fn to_ole_dropeffect(self) -> u32 {
        self.0 & 0x7
    }
    /// Wayland `wl_data_device_manager.dnd_action` bits
    /// (copy 1, move 2, ask 4; no link exists).
    pub fn from_wayland_bits(bits: u32) -> Self {
        let mut mask = 0;
        if bits & 1 != 0 {
            mask |= Self::COPY;
        }
        if bits & 2 != 0 {
            mask |= Self::MOVE;
        }
        if bits & 4 != 0 {
            mask |= Self::ASK;
        }
        Self(mask)
    }
    pub fn to_wayland_bits(self) -> u32 {
        let mut bits = 0;
        if self.0 & Self::COPY != 0 {
            bits |= 1;
        }
        if self.0 & Self::MOVE != 0 {
            bits |= 2;
        }
        if self.0 & Self::ASK != 0 {
            bits |= 4;
        }
        bits
    }
    /// macOS `NSDragOperation` mask (copy 1, link 2, generic 4,
    /// private 8, move 16, delete 32). Generic is treated as copy
    /// (the destination decides, copy is the safe decision) and
    /// delete is never accepted as a file-drop action.
    pub fn from_ns_drag_operation(mask: u64) -> Self {
        let mut bits = 0;
        if mask & (1 | 4) != 0 {
            bits |= Self::COPY;
        }
        if mask & 2 != 0 {
            bits |= Self::LINK;
        }
        if mask & 8 != 0 {
            bits |= Self::PRIVATE;
        }
        if mask & 16 != 0 {
            bits |= Self::MOVE;
        }
        Self(bits)
    }
    pub fn to_ns_drag_operation(self) -> u64 {
        let mut mask = 0u64;
        if self.0 & Self::COPY != 0 {
            mask |= 1;
        }
        if self.0 & Self::LINK != 0 {
            mask |= 2;
        }
        if self.0 & Self::PRIVATE != 0 {
            mask |= 8;
        }
        if self.0 & Self::MOVE != 0 {
            mask |= 16;
        }
        mask
    }
    /// XDND action atom names from `XdndActionList`.
    pub fn from_xdnd_action_names(names: &[&str]) -> Self {
        let mut bits = 0;
        for name in names {
            bits |= match *name {
                "XdndActionCopy" => Self::COPY,
                "XdndActionMove" => Self::MOVE,
                "XdndActionLink" => Self::LINK,
                "XdndActionAsk" => Self::ASK,
                "XdndActionPrivate" => Self::PRIVATE,
                _ => 0,
            };
        }
        Self(bits)
    }
    pub fn names(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (bit, name) in [
            (Self::COPY, "copy"),
            (Self::MOVE, "move"),
            (Self::LINK, "link"),
            (Self::ASK, "ask"),
            (Self::PRIVATE, "private"),
        ] {
            if self.0 & bit != 0 {
                out.push(name);
            }
        }
        out
    }
}

/// Protocol an external drop arrived over; decides who deletes
/// the originals on a Move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalDropProtocol {
    Xdnd,
    Wayland,
    Ole,
    NsDragging,
    /// Shell drop with no negotiation (Windows `WM_DROPFILES`):
    /// the shell already decided, and it decided copy.
    ShellDrop,
    Unknown,
}

impl ExternalDropProtocol {
    /// True when the source deletes originals after we report a
    /// successful Move (XDND/Wayland), so we execute a copy.
    pub fn source_deletes_on_move(self) -> bool {
        matches!(
            self,
            ExternalDropProtocol::Xdnd | ExternalDropProtocol::Wayland
        )
    }
}

/// Negotiate the performed action for an external drop.
///
/// Modifiers win when the source offered that action (Alt link,
/// Ctrl copy, Shift move — the same rules as internal drags);
/// otherwise the source's suggestion is honored when offered;
/// otherwise copy when offered, else move, else link. Ask/Private
/// suggestions resolve to copy: we never pop an action menu
/// mid-drop, and copy is the non-destructive reading. No offered
/// action at all is `None` (refuse the drop, report no action).
pub fn negotiate_external_drop(
    offered: DropActionMask,
    suggested: Option<DropEffect>,
    mods: DragModifiers,
) -> DropEffect {
    let wanted = if mods.alt || (mods.ctrl && mods.shift) {
        Some(DropEffect::Link)
    } else if mods.ctrl || mods.meta {
        Some(DropEffect::Copy)
    } else if mods.shift {
        Some(DropEffect::Move)
    } else {
        None
    };
    if let Some(want) = wanted {
        if offered.contains(want) {
            return want;
        }
        // Modifier asked for an action the source never offered:
        // fall through to the suggestion/default rather than
        // performing an unoffered action or refusing outright.
    }
    if let Some(suggestion) = suggested {
        if offered.contains(suggestion) {
            return suggestion;
        }
    }
    for fallback in [DropEffect::Copy, DropEffect::Move, DropEffect::Link] {
        if offered.contains(fallback) {
            return fallback;
        }
    }
    DropEffect::None
}

/// A negotiated external drop: `plan` is what to execute,
/// `performed` is the action to report to the source, and
/// `source_deletes` says the source removes the originals itself
/// (so `plan` executes Copy for a performed Move).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalDropPlan {
    pub plan: DropPlan,
    pub performed: DropEffect,
    pub source_deletes: bool,
}

impl ExternalDropPlan {
    pub fn is_legal(&self) -> bool {
        self.plan.is_legal() && self.performed != DropEffect::None
    }
    /// Status text naming the performed action, not the execution
    /// copy a source-deletes Move runs as.
    pub fn describe(&self) -> String {
        if self.performed == DropEffect::Move && self.plan.effect == DropEffect::Copy {
            let mut text = self.plan.describe();
            if let Some(rest) = text.strip_prefix("Copy ") {
                text = format!("Move {rest}");
            }
            text
        } else {
            self.plan.describe()
        }
    }
}

/// Plan an external drop from the offered/suggested actions and
/// the protocol's move semantics.
pub fn plan_external_drop(
    sources: &[PathBuf],
    dest_dir: &Path,
    offered: DropActionMask,
    suggested: Option<DropEffect>,
    mods: DragModifiers,
    protocol: ExternalDropProtocol,
) -> ExternalDropPlan {
    let performed = negotiate_external_drop(offered, suggested, mods);
    plan_external_drop_negotiated(
        sources,
        dest_dir,
        performed,
        protocol.source_deletes_on_move(),
    )
}

/// Plan an external drop whose action is already negotiated
/// (the platform event carries the performed action and whether
/// the source deletes on Move).
pub fn plan_external_drop_negotiated(
    sources: &[PathBuf],
    dest_dir: &Path,
    performed: DropEffect,
    source_deletes: bool,
) -> ExternalDropPlan {
    let execution = if performed == DropEffect::Move && source_deletes {
        DropEffect::Copy
    } else {
        performed
    };
    // Validation follows the performed action: a Move onto the
    // source's own folder is a no-op even though it executes as
    // a copy while the source deletes the original.
    let plan = plan_drop_validated(sources, dest_dir, execution, performed);
    let performed = if plan.sources.is_empty() {
        DropEffect::None
    } else {
        performed
    };
    ExternalDropPlan {
        plan,
        performed,
        source_deletes: source_deletes && performed == DropEffect::Move,
    }
}

/// Edge auto-scroll velocity (logical px per second, signed) for a
/// drag pointer at `y` inside a viewport `[top, bottom]`: zero in
/// the middle, ramping up inside `edge` px of either end so a
/// huge folder can be drag-scrolled without the wheel. Clamped to
/// `max_speed` so the list never runs away from the pointer.
pub fn drag_autoscroll_velocity(y: f32, top: f32, bottom: f32, edge: f32, max_speed: f32) -> f32 {
    if !y.is_finite() || bottom <= top || edge <= 0.0 || max_speed <= 0.0 {
        return 0.0;
    }
    let edge = edge.min((bottom - top) / 2.0);
    if y < top + edge {
        let depth = ((top + edge - y) / edge).clamp(0.0, 1.0);
        -max_speed * depth * depth
    } else if y > bottom - edge {
        let depth = ((y - (bottom - edge)) / edge).clamp(0.0, 1.0);
        max_speed * depth * depth
    } else {
        0.0
    }
}

/// Spring-loaded folder hover: hovering a folder during a drag for
/// `delay_ms` opens it (macOS Finder behavior), letting a drag
/// burrow into nested folders without dropping. Pure state
/// machine over a caller-supplied clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpringLoad {
    target: Option<PathBuf>,
    since_ms: u64,
    fired: bool,
    pub delay_ms: u64,
}

impl Default for SpringLoad {
    fn default() -> Self {
        Self::new(700)
    }
}

impl SpringLoad {
    pub fn new(delay_ms: u64) -> Self {
        Self {
            target: None,
            since_ms: 0,
            fired: false,
            delay_ms,
        }
    }
    /// Report the folder currently hovered (or `None`). Returns
    /// the folder to open exactly once per hover, when the delay
    /// elapses; moving to a different folder restarts the timer.
    pub fn hover(&mut self, target: Option<&Path>, now_ms: u64) -> Option<PathBuf> {
        match target {
            None => {
                self.target = None;
                self.fired = false;
                None
            }
            Some(path) => {
                if self.target.as_deref() != Some(path) {
                    self.target = Some(path.to_path_buf());
                    self.since_ms = now_ms;
                    self.fired = false;
                    return None;
                }
                if !self.fired && now_ms.saturating_sub(self.since_ms) >= self.delay_ms {
                    self.fired = true;
                    return self.target.clone();
                }
                None
            }
        }
    }
    pub fn pending(&self) -> Option<&Path> {
        if self.fired {
            None
        } else {
            self.target.as_deref()
        }
    }
    pub fn reset(&mut self) {
        self.target = None;
        self.fired = false;
    }
}

/// Rubber-band (marquee) selection: indices of rows intersecting
/// the drag rectangle, for list geometry (`row_h`, `scroll`,
/// `top`). Rows are display indices; the caller maps them through
/// its visible-order list. O(rows in band), not O(folder): the
/// first/last row come from arithmetic, and a band covering a
/// 100k folder still only enumerates what it covers.
pub fn marquee_rows(
    y0: f32,
    y1: f32,
    top: f32,
    scroll: f32,
    row_h: f32,
    item_count: usize,
) -> std::ops::Range<usize> {
    if row_h <= 0.0 || item_count == 0 || !y0.is_finite() || !y1.is_finite() {
        return 0..0;
    }
    let (lo, hi) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
    let first = ((lo - top + scroll) / row_h).floor();
    // End is exclusive: a band ending exactly on a row boundary
    // does not select the row below it.
    let end_f = ((hi - top + scroll) / row_h).ceil();
    let start = first.max(0.0) as usize;
    let end = (end_f.max(0.0) as i64).clamp(0, item_count as i64) as usize;
    start.min(item_count)..end.max(start.min(item_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(ctrl: bool, shift: bool, alt: bool) -> DragModifiers {
        DragModifiers {
            ctrl,
            shift,
            alt,
            meta: false,
        }
    }
    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn explorer_modifier_rules() {
        assert_eq!(
            resolve_drop_effect(mods(false, false, false), true),
            DropEffect::Move
        );
        assert_eq!(
            resolve_drop_effect(mods(false, false, false), false),
            DropEffect::Copy
        );
        assert_eq!(
            resolve_drop_effect(mods(true, false, false), true),
            DropEffect::Copy
        );
        assert_eq!(
            resolve_drop_effect(mods(false, true, false), false),
            DropEffect::Move
        );
        assert_eq!(
            resolve_drop_effect(mods(false, false, true), true),
            DropEffect::Link
        );
        assert_eq!(
            resolve_drop_effect(mods(true, true, false), true),
            DropEffect::Link
        );
        let cmd = DragModifiers {
            meta: true,
            ..Default::default()
        };
        assert_eq!(resolve_drop_effect(cmd, true), DropEffect::Copy);
    }

    #[test]
    fn volume_keys() {
        assert_eq!(volume_key(&p("C:\\Users\\a")), "C:");
        assert_eq!(volume_key(&p("d:\\x")), "D:");
        assert_eq!(volume_key(&p("\\\\srv\\share\\dir\\f")), "\\\\srv\\share");
        assert!(same_volume(&p("C:\\a"), &p("c:\\b")));
        assert!(!same_volume(&p("C:\\a"), &p("D:\\b")));
        assert!(same_volume(&p("/home/a"), &p("/tmp/b")));
        assert!(!same_volume(&p("relative/a"), &p("/tmp/b")));
    }

    #[test]
    fn plan_rejects_into_itself_and_covered() {
        let plan = plan_drop(
            &[p("/a/b"), p("/a/b/c.txt"), p("/x/y.txt")],
            &p("/a/b/sub"),
            mods(false, false, false),
        );
        // /a/b into its own subfolder: rejected; the file inside
        // it is covered AND into-itself (first reason wins by
        // check order: into-itself via dest under /a/b/c.txt? no,
        // dest is not under the file, so covered-by-parent).
        assert_eq!(plan.sources, vec![p("/x/y.txt")]);
        assert_eq!(plan.rejected.len(), 2);
        assert_eq!(plan.rejected[0].1, DropReject::IntoItself);
        assert_eq!(plan.rejected[1].1, DropReject::CoveredByParent);
        assert!(plan.is_legal());
    }

    #[test]
    fn plan_same_folder_move_noop_copy_legal() {
        let move_plan = plan_drop(&[p("/a/f.txt")], &p("/a"), mods(false, false, false));
        assert_eq!(move_plan.effect, DropEffect::None);
        assert_eq!(move_plan.rejected[0].1, DropReject::SameFolder);
        let copy_plan = plan_drop(&[p("/a/f.txt")], &p("/a"), mods(true, false, false));
        assert_eq!(copy_plan.effect, DropEffect::Copy);
        assert_eq!(copy_plan.sources, vec![p("/a/f.txt")]);
        // Mixed: one same-folder, one elsewhere, move drops the rest.
        let mixed = plan_drop(
            &[p("/a/f.txt"), p("/b/g.txt")],
            &p("/a"),
            mods(false, true, false),
        );
        assert_eq!(mixed.effect, DropEffect::Move);
        assert_eq!(mixed.sources, vec![p("/b/g.txt")]);
    }

    #[test]
    fn plan_cross_volume_default_copy_and_describe() {
        let plan = plan_drop(
            &[p("C:\\a\\f.txt")],
            &p("D:\\dest"),
            mods(false, false, false),
        );
        assert_eq!(plan.effect, DropEffect::Copy);
        assert_eq!(plan.describe(), "Copy f.txt to dest");
        let plan = plan_drop(
            &[p("/a/f.txt"), p("/a/g.txt")],
            &p("/b/Documents"),
            mods(false, false, false),
        );
        assert_eq!(plan.describe(), "Move 2 items to Documents");
    }

    #[test]
    fn autoscroll_ramps_and_clamps() {
        assert_eq!(
            drag_autoscroll_velocity(400.0, 100.0, 700.0, 48.0, 900.0),
            0.0
        );
        assert_eq!(
            drag_autoscroll_velocity(100.0, 100.0, 700.0, 48.0, 900.0),
            -900.0
        );
        assert_eq!(
            drag_autoscroll_velocity(700.0, 100.0, 700.0, 48.0, 900.0),
            900.0
        );
        let mid = drag_autoscroll_velocity(124.0, 100.0, 700.0, 48.0, 900.0);
        assert!(mid < 0.0 && mid > -900.0);
        assert_eq!(
            drag_autoscroll_velocity(f32::NAN, 0.0, 10.0, 5.0, 100.0),
            0.0
        );
    }

    #[test]
    fn spring_load_fires_once_per_hover() {
        let mut spring = SpringLoad::new(700);
        assert_eq!(spring.hover(Some(&p("/a")), 0), None);
        assert_eq!(spring.hover(Some(&p("/a")), 699), None);
        assert_eq!(spring.hover(Some(&p("/a")), 700), Some(p("/a")));
        assert_eq!(spring.hover(Some(&p("/a")), 5000), None);
        // Moving away and back restarts.
        assert_eq!(spring.hover(None, 5100), None);
        assert_eq!(spring.hover(Some(&p("/a")), 5200), None);
        assert_eq!(spring.hover(Some(&p("/b")), 5300), None);
        assert_eq!(spring.hover(Some(&p("/b")), 6000), Some(p("/b")));
    }

    #[test]
    fn marquee_rows_arithmetic() {
        // Rows 28px, top 100, no scroll: band 100..184 covers 0,1,2.
        assert_eq!(marquee_rows(100.0, 184.0, 100.0, 0.0, 28.0, 100_000), 0..3);
        // Reversed band, scrolled.
        assert_eq!(
            marquee_rows(184.0, 100.0, 100.0, 280.0, 28.0, 100_000),
            10..13
        );
        // Clamped to count; degenerate inputs empty.
        assert_eq!(marquee_rows(0.0, 1e9, 0.0, 0.0, 28.0, 10), 0..10);
        assert_eq!(marquee_rows(0.0, 10.0, 0.0, 0.0, 0.0, 10), 0..0);
    }

    #[test]
    fn external_action_mask_protocol_conversions() {
        let mask = DropActionMask::from_ole_dropeffect(1 | 2 | 4 | 0x8000_0000);
        assert!(mask.contains(DropEffect::Copy));
        assert!(mask.contains(DropEffect::Move));
        assert!(mask.contains(DropEffect::Link));
        assert_eq!(mask.to_ole_dropeffect(), 7);
        // Wayland has no link; ask round-trips.
        let wayland = DropActionMask::from_wayland_bits(1 | 2 | 4);
        assert_eq!(wayland.to_wayland_bits(), 7);
        assert!(!wayland.contains(DropEffect::Link));
        assert_eq!(
            DropActionMask::new(DropActionMask::LINK).to_wayland_bits(),
            0
        );
        // NSDragOperation: generic reads as copy, delete refused.
        let ns = DropActionMask::from_ns_drag_operation(4 | 2 | 16 | 32);
        assert!(ns.contains(DropEffect::Copy));
        assert!(ns.contains(DropEffect::Link));
        assert!(ns.contains(DropEffect::Move));
        assert_eq!(ns.to_ns_drag_operation(), 1 | 2 | 16);
        let xdnd = DropActionMask::from_xdnd_action_names(&[
            "XdndActionCopy",
            "XdndActionMove",
            "XdndActionBogus",
        ]);
        assert_eq!(xdnd.names(), vec!["copy", "move"]);
    }

    #[test]
    fn external_negotiation_modifiers_suggestion_offered_only() {
        let both = DropActionMask::new(DropActionMask::COPY | DropActionMask::MOVE);
        // Suggestion honored; modifiers override when offered.
        assert_eq!(
            negotiate_external_drop(both, Some(DropEffect::Move), mods(false, false, false)),
            DropEffect::Move
        );
        assert_eq!(
            negotiate_external_drop(both, Some(DropEffect::Move), mods(true, false, false)),
            DropEffect::Copy
        );
        assert_eq!(
            negotiate_external_drop(both, Some(DropEffect::Copy), mods(false, true, false)),
            DropEffect::Move
        );
        // Unoffered actions are never performed: Shift+move against
        // a copy-only source copies; a move suggestion against a
        // copy-only source copies.
        assert_eq!(
            negotiate_external_drop(
                DropActionMask::copy_only(),
                Some(DropEffect::Move),
                mods(false, true, false)
            ),
            DropEffect::Copy
        );
        // Ask/private-only and empty offers refuse.
        assert_eq!(
            negotiate_external_drop(
                DropActionMask::new(DropActionMask::ASK),
                None,
                mods(false, false, false)
            ),
            DropEffect::None
        );
        assert_eq!(
            negotiate_external_drop(DropActionMask::default(), None, mods(false, false, false)),
            DropEffect::None
        );
        // Link only when offered.
        let link = DropActionMask::new(DropActionMask::COPY | DropActionMask::LINK);
        assert_eq!(
            negotiate_external_drop(link, None, mods(false, false, true)),
            DropEffect::Link
        );
    }

    #[test]
    fn external_move_source_deletes_vs_destination_moves() {
        let src = [p("/a/f.txt")];
        // XDND/Wayland: execute copy, report move, source deletes.
        for protocol in [ExternalDropProtocol::Xdnd, ExternalDropProtocol::Wayland] {
            let plan = plan_external_drop(
                &src,
                &p("/b"),
                DropActionMask::new(DropActionMask::COPY | DropActionMask::MOVE),
                Some(DropEffect::Move),
                mods(false, false, false),
                protocol,
            );
            assert_eq!(plan.performed, DropEffect::Move);
            assert_eq!(plan.plan.effect, DropEffect::Copy);
            assert!(plan.source_deletes);
            assert_eq!(plan.describe(), "Move f.txt to b");
        }
        // OLE/macOS: destination performs the move itself.
        for protocol in [ExternalDropProtocol::Ole, ExternalDropProtocol::NsDragging] {
            let plan = plan_external_drop(
                &src,
                &p("/b"),
                DropActionMask::new(DropActionMask::COPY | DropActionMask::MOVE),
                Some(DropEffect::Move),
                mods(false, false, false),
                protocol,
            );
            assert_eq!(plan.plan.effect, DropEffect::Move);
            assert!(!plan.source_deletes);
        }
        // A performed Move onto the source folder is still a no-op,
        // even though XDND execution would be a copy.
        let plan = plan_external_drop_negotiated(&src, &p("/a"), DropEffect::Move, true);
        assert!(!plan.is_legal());
        assert_eq!(plan.performed, DropEffect::None);
        assert_eq!(plan.plan.rejected[0].1, DropReject::SameFolder);
    }
}
