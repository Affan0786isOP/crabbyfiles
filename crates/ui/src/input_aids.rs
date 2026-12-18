//! Real input-path wiring for the keyboard aids in
//! [`crate::a11y_settings`]: sticky keys, slow keys and bounce
//! keys, applied to the platform [`Key`]/[`Modifiers`] stream
//! every surface actually receives.
//!
//! Before this module the models existed and
//! [`crate::a11y_wiring::A11ySurface`] exposed tap/filter helpers,
//! but no surface called them: Explorer hardcoded
//! `sticky_keys: false` / `KeyFilter::default()` in its settings
//! resolution and fed raw platform keys straight to `on_key`, so
//! enabling the aids (had the toggles existed) would have done
//! nothing. Surfaces now route every key event through
//! [`InputAids`] first:
//!
//! * a modifier pressed and released *alone* is a sticky tap
//!   (latch, then lock, then release — Windows semantics);
//!   a modifier held while another key goes down is an ordinary
//!   chord and never latches;
//! * non-modifier keys pass the slow/bounce filter: bounce
//!   repeats inside the window are suppressed, slow keys are
//!   held as *pending* and delivered by [`InputAids::poll`] once
//!   the accept delay elapses (released early = discarded);
//! * delivered keys carry latched/locked sticky modifiers merged
//!   into their [`Modifiers`]; latched modifiers are consumed by
//!   that delivery, locked ones persist.
//!
//! Platform reality (honest limits): the platform layer has no
//! dedicated modifier-key variant, so modifier presses arrive as
//! `Key::Unknown(code)` with a backend-specific code (Windows VK,
//! X11 keysym, Wayland evdev). [`modifier_for_key`] recognises
//! all three code spaces, but the macOS
//! backend does not yet emit modifier-only events at all
//! (no `flagsChanged` handling), so sticky taps cannot be
//! detected there until the platform layer sends them. Slow keys
//! delivery granularity is the surface's poll cadence.

use platform::{Key, Modifiers};

use crate::a11y_settings::{
    AccessibilitySettings, KeyFilterState, Modifier, StickyKeys, StickyState,
};

/// Which modifier a platform key event is, if it is a modifier
/// key itself. Codes are backend-specific `Key::Unknown` values:
/// Windows virtual-key codes, X11 keysyms, Wayland evdev codes
/// and macOS key codes (the last only once the backend emits
/// them). The spaces overlap in principle; the values chosen
/// are unambiguous in practice because each backend only ever
/// produces its own space and the ranges below do not collide
/// with a *different* modifier in another space.
pub fn modifier_for_key(key: Key) -> Option<Modifier> {
    let Key::Unknown(code) = key else {
        return None;
    };
    // NOTE: macOS key codes are deliberately absent. The macOS
    // backend emits no modifier-only events, and its codes
    // (54-62) collide with evdev codes for CapsLock/F1-F4/Alt,
    // so recognising them would latch modifiers on Wayland
    // when the user presses CapsLock. Add them only together
    // with a backend tag on the event.
    Some(match code {
        // Shift: VK_SHIFT/LSHIFT/RSHIFT, XK_Shift_L/R, evdev
        // KEY_LEFTSHIFT/RIGHTSHIFT.
        0x10 | 0xA0 | 0xA1 | 0xFFE1 | 0xFFE2 | 42 | 54 => Modifier::Shift,
        // Control: VK_CONTROL/L/R, XK_Control_L/R, evdev
        // KEY_LEFTCTRL/RIGHTCTRL.
        0x11 | 0xA2 | 0xA3 | 0xFFE3 | 0xFFE4 | 29 | 97 => Modifier::Control,
        // Alt: VK_MENU/LMENU/RMENU, XK_Alt_L/R, evdev
        // KEY_LEFTALT/RIGHTALT.
        0x12 | 0xA4 | 0xA5 | 0xFFE9 | 0xFFEA | 56 | 100 => Modifier::Alt,
        // Super: VK_LWIN/RWIN, XK_Super_L/R, evdev
        // KEY_LEFTMETA/RIGHTMETA.
        0x5B | 0x5C | 0xFFEB | 0xFFEC | 125 | 126 => Modifier::Super,
        _ => return None,
    })
}

/// Stable code for the slow/bounce filter (same physical key =
/// same code across press/release/repeat).
pub fn key_code(key: Key) -> u32 {
    match key {
        Key::Char(c) => 0x1000 + c as u32,
        Key::Enter => 1,
        Key::Escape => 2,
        Key::Backspace => 3,
        Key::Delete => 4,
        Key::Tab => 5,
        Key::Space => 6,
        Key::Left => 7,
        Key::Right => 8,
        Key::Up => 9,
        Key::Down => 10,
        Key::Home => 11,
        Key::End => 12,
        Key::PageUp => 13,
        Key::PageDown => 14,
        Key::F(n) => 0x100 + n as u32,
        // Saturating: a hostile/buggy backend code near u32::MAX
        // must not overflow-panic the input path.
        Key::Unknown(code) => 0x1_0000u32.saturating_add(code),
    }
}

/// A key the surface should act on now, with sticky modifiers
/// already merged. `sticky_applied` lists the modifiers sticky
/// keys contributed (so the surface can suppress/transform the
/// companion text event the OS still emits, since the OS never
/// saw the modifier held).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveredKey {
    pub key: Key,
    pub modifiers: Modifiers,
    pub sticky_applied: [bool; 4], // shift, ctrl, alt, super
}

impl DeliveredKey {
    pub fn sticky_any(&self) -> bool {
        self.sticky_applied.iter().any(|b| *b)
    }
    /// Sticky Ctrl/Alt/Super make this a shortcut: the companion
    /// text event must be dropped, exactly as the OS drops text
    /// for a physically-held Ctrl.
    pub fn sticky_shortcut(&self) -> bool {
        self.sticky_applied[1] || self.sticky_applied[2] || self.sticky_applied[3]
    }
}

/// What a key-down did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyDownOutcome {
    /// Act on this key now.
    Deliver(DeliveredKey),
    /// Slow keys: held pending the accept delay; `poll` will
    /// deliver it if still held. Companion text must be buffered.
    Pending,
    /// Bounce-filtered repeat, auto-repeat of a pending key, or
    /// a modifier key itself. Companion text must be dropped
    /// (for non-modifier keys).
    Suppressed,
    /// A modifier key went down (sticky candidate). Not a
    /// character; no companion text follows.
    ModifierDown(Modifier),
}

/// What a key-up did, so the surface can repaint the sticky
/// indicator / drop buffered text / announce the change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyUpOutcome {
    /// Nothing changed.
    None,
    /// A sticky tap completed: modifier is now in this state.
    StickyTap(Modifier, StickyState),
    /// A pending slow key was released before the accept delay:
    /// it is discarded, buffered text must be dropped.
    PendingCancelled(Key),
}

/// The per-surface input-aids pipeline. Settings are passed per
/// call (the surface owns them) so a Settings toggle takes
/// effect on the next key without rebuilding state; turning
/// sticky keys off clears latches via [`Self::settings_changed`].
#[derive(Default)]
pub struct InputAids {
    sticky: StickyKeys,
    filter_state: KeyFilterState,
    /// Modifier currently held alone (sticky-tap candidate).
    /// Cleared when any other key goes down (it became a chord).
    modifier_candidate: Option<Modifier>,
    /// Modifiers physically held right now (distinct). Tracking
    /// the set — not just the candidate — is what makes modifier
    /// auto-repeat harmless: a repeat of the held modifier is not
    /// a second modifier starting a chord.
    held_modifiers: Vec<Modifier>,
    /// Slow-keys pending press awaiting the accept delay.
    pending: Option<(Key, Modifiers)>,
    /// Non-modifier keys currently physically down (repeat guard).
    down: Vec<Key>,
    /// Keys whose press was suppressed (bounce window, or a
    /// second key while a slow key is pending). Their auto-repeat
    /// must stay suppressed until release; previously the repeat
    /// path delivered them, so simply holding a bounce-suppressed
    /// key defeated bounce keys entirely.
    suppressed: Vec<Key>,
}

impl InputAids {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sticky_state(&self, m: Modifier) -> StickyState {
        self.sticky.state(m)
    }

    pub fn sticky_active(&self) -> Vec<Modifier> {
        self.sticky.active()
    }

    pub fn sticky_any(&self) -> bool {
        self.sticky.any_active()
    }

    /// True while a slow key is pending (surface should poll
    /// promptly and show the pending state).
    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn clear_sticky(&mut self) {
        self.sticky.clear();
        self.modifier_candidate = None;
    }

    /// Bounded health report for debug UI / tests: how much
    /// in-flight state the pipeline is holding. `down` is capped
    /// (see `key_down`), so a backend that never sends key-ups
    /// cannot grow this without limit.
    pub fn diagnose(&self) -> InputAidsDiagnosis {
        InputAidsDiagnosis {
            sticky_active: self.sticky.active(),
            modifier_candidate: self.modifier_candidate,
            held_modifiers: self.held_modifiers.len(),
            pending_slow_key: self.pending.map(|(k, _)| k),
            keys_down: self.down.len(),
            keys_suppressed: self.suppressed.len(),
        }
    }

    /// React to a settings change: disabling sticky keys drops
    /// latches/locks; disabling slow keys drops a pending press
    /// (it would otherwise mature under rules the user just
    /// turned off — or never, if poll stops being called).
    pub fn settings_changed(&mut self, settings: &AccessibilitySettings) {
        if !settings.sticky_keys {
            self.clear_sticky();
        }
        if !settings.key_filter.slow_keys {
            self.pending = None;
        }
    }

    fn deliver(&mut self, key: Key, mut modifiers: Modifiers, sticky_on: bool) -> DeliveredKey {
        let mut applied = [false; 4];
        if sticky_on {
            for m in self.sticky.consume_for_key() {
                match m {
                    Modifier::Shift => {
                        applied[0] = !modifiers.shift;
                        modifiers.shift = true;
                    }
                    Modifier::Control => {
                        applied[1] = !modifiers.ctrl;
                        modifiers.ctrl = true;
                    }
                    Modifier::Alt => {
                        applied[2] = !modifiers.alt;
                        modifiers.alt = true;
                    }
                    Modifier::Super => {
                        applied[3] = !modifiers.meta;
                        modifiers.meta = true;
                    }
                }
            }
        }
        DeliveredKey {
            key,
            modifiers,
            sticky_applied: applied,
        }
    }

    pub fn key_down(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        now_ms: u64,
        settings: &AccessibilitySettings,
    ) -> KeyDownOutcome {
        if let Some(m) = modifier_for_key(key) {
            if self.held_modifiers.contains(&m) {
                // Auto-repeat of the held modifier (or the other
                // physical key for the same modifier): not a new
                // chord. Previously this cleared the candidate, so
                // holding Shift past the OS repeat delay and then
                // releasing it never latched.
                return KeyDownOutcome::ModifierDown(m);
            }
            // A second, different modifier while one is held is a
            // chord in the making, not two taps.
            if !self.held_modifiers.is_empty() {
                self.modifier_candidate = None;
            } else if settings.sticky_keys {
                self.modifier_candidate = Some(m);
            }
            self.held_modifiers.push(m);
            return KeyDownOutcome::ModifierDown(m);
        }
        // Any real key while a modifier is held makes it a chord.
        self.modifier_candidate = None;
        if self.down.contains(&key) {
            // Auto-repeat. A repeat of the pending slow key must
            // not restart the accept timer; a repeat of a
            // suppressed press stays suppressed until release;
            // repeats of an accepted key are ordinary repeats and
            // pass through (bounce keys only filters after a
            // release).
            if self.pending.is_some_and(|(k, _)| k == key) {
                return KeyDownOutcome::Pending;
            }
            if self.suppressed.contains(&key) {
                return KeyDownOutcome::Suppressed;
            }
            return KeyDownOutcome::Deliver(self.deliver(key, modifiers, settings.sticky_keys));
        }
        // Bound the down-set: a backend that drops key-ups (focus
        // loss mid-chord) must not grow it forever. Evict the
        // oldest non-pending key; its eventual release is a no-op.
        const MAX_KEYS_DOWN: usize = 64;
        if self.down.len() >= MAX_KEYS_DOWN {
            if let Some(pos) = self
                .down
                .iter()
                .position(|k| !self.pending.is_some_and(|(pk, _)| pk == *k))
            {
                let evicted = self.down.remove(pos);
                self.suppressed.retain(|k| *k != evicted);
            }
        }
        self.down.push(key);
        if self.pending.is_some() {
            // A slow key is already pending and the filter model
            // tracks exactly one press: feeding this newcomer to
            // it would overwrite the pending key's start time and
            // the pending key would never mature. Suppress the
            // newcomer without touching the filter.
            self.suppressed.push(key);
            return KeyDownOutcome::Suppressed;
        }
        let accepted = settings
            .key_filter
            .key_down(&mut self.filter_state, key_code(key), now_ms);
        if accepted {
            KeyDownOutcome::Deliver(self.deliver(key, modifiers, settings.sticky_keys))
        } else if settings.key_filter.slow_keys
            && self.pending.is_none()
            && !self.bounce_suppressed(key, now_ms, settings)
        {
            self.pending = Some((key, modifiers));
            KeyDownOutcome::Pending
        } else {
            // Bounce-suppressed (or a second key while one is
            // pending: the filter model tracks one key, so the
            // newcomer is suppressed rather than queued).
            if !self.suppressed.contains(&key) {
                self.suppressed.push(key);
            }
            KeyDownOutcome::Suppressed
        }
    }

    /// The filter model returns a bare bool; distinguish "slow
    /// keys holding" from "bounce suppressed" by re-checking the
    /// bounce condition against the recorded release. The model
    /// exposes no accessor, so track it here via a probe: a
    /// bounce-suppressed press is one the model rejected while
    /// slow keys would also reject — ambiguous from outside.
    /// Instead, `key_down` above only reaches the pending branch
    /// when the press was not accepted; we decide by whether a
    /// poll could ever accept it: bounce rejection clears the
    /// model's down-tracking, slow holding sets it. Polling at
    /// `now + delay` on a clone would tell, but the state is not
    /// `Clone`-observable... it is `Copy`, so probe a copy.
    fn bounce_suppressed(&self, _key: Key, now_ms: u64, settings: &AccessibilitySettings) -> bool {
        let mut probe = self.filter_state;
        !settings.key_filter.poll(
            &mut probe,
            now_ms.saturating_add(settings.key_filter.accept_delay_ms),
        )
    }

    pub fn key_up(
        &mut self,
        key: Key,
        now_ms: u64,
        settings: &AccessibilitySettings,
    ) -> KeyUpOutcome {
        if let Some(m) = modifier_for_key(key) {
            self.held_modifiers.retain(|h| *h != m);
            if self.modifier_candidate == Some(m) {
                self.modifier_candidate = None;
                if settings.sticky_keys {
                    let state = self.sticky.tap(m);
                    return KeyUpOutcome::StickyTap(m, state);
                }
            }
            return KeyUpOutcome::None;
        }
        self.down.retain(|k| *k != key);
        self.suppressed.retain(|k| *k != key);
        settings
            .key_filter
            .key_up(&mut self.filter_state, key_code(key), now_ms);
        if self.pending.is_some_and(|(k, _)| k == key) {
            self.pending = None;
            return KeyUpOutcome::PendingCancelled(key);
        }
        KeyUpOutcome::None
    }

    /// Deliver a matured slow key, if the accept delay elapsed.
    pub fn poll(&mut self, now_ms: u64, settings: &AccessibilitySettings) -> Option<DeliveredKey> {
        let (key, modifiers) = self.pending?;
        if settings.key_filter.poll(&mut self.filter_state, now_ms) {
            self.pending = None;
            Some(self.deliver(key, modifiers, settings.sticky_keys))
        } else {
            None
        }
    }

    /// Direct sticky tap (AT command / on-screen keyboard path).
    pub fn sticky_tap(&mut self, m: Modifier, settings: &AccessibilitySettings) -> Vec<Modifier> {
        if settings.sticky_keys {
            self.sticky.tap(m);
        }
        self.sticky.active()
    }

    /// Consume latched modifiers for a key delivered outside
    /// `key_down` (legacy helper kept for the wiring layer).
    pub fn sticky_consume(&mut self, settings: &AccessibilitySettings) -> Vec<Modifier> {
        if settings.sticky_keys {
            self.sticky.consume_for_key()
        } else {
            Vec::new()
        }
    }

    /// Legacy filter entry points (wiring layer compatibility).
    pub fn filter_key_down(
        &mut self,
        code: u32,
        now_ms: u64,
        settings: &AccessibilitySettings,
    ) -> bool {
        settings
            .key_filter
            .key_down(&mut self.filter_state, code, now_ms)
    }
    pub fn filter_poll(&mut self, now_ms: u64, settings: &AccessibilitySettings) -> bool {
        settings.key_filter.poll(&mut self.filter_state, now_ms)
    }
    pub fn filter_key_up(&mut self, code: u32, now_ms: u64, settings: &AccessibilitySettings) {
        settings
            .key_filter
            .key_up(&mut self.filter_state, code, now_ms);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputAidsDiagnosis {
    pub sticky_active: Vec<Modifier>,
    pub modifier_candidate: Option<Modifier>,
    pub held_modifiers: usize,
    pub pending_slow_key: Option<Key>,
    pub keys_down: usize,
    pub keys_suppressed: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a11y_settings::KeyFilter;

    fn settings(sticky: bool, slow: bool, bounce: bool) -> AccessibilitySettings {
        AccessibilitySettings {
            sticky_keys: sticky,
            key_filter: KeyFilter {
                slow_keys: slow,
                accept_delay_ms: 500,
                bounce_keys: bounce,
                bounce_window_ms: 500,
            },
            ..Default::default()
        }
        .clamped()
    }

    const CTRL_VK: Key = Key::Unknown(0x11);
    const SHIFT_VK: Key = Key::Unknown(0xA0);

    #[test]
    fn modifier_codes_across_backends() {
        assert_eq!(
            modifier_for_key(Key::Unknown(0x11)),
            Some(Modifier::Control)
        );
        assert_eq!(
            modifier_for_key(Key::Unknown(0xFFE1)),
            Some(Modifier::Shift)
        );
        assert_eq!(modifier_for_key(Key::Unknown(125)), Some(Modifier::Super));
        assert_eq!(modifier_for_key(Key::Unknown(100)), Some(Modifier::Alt));
        assert_eq!(modifier_for_key(Key::Char('a')), None);
        assert_eq!(modifier_for_key(Key::Unknown(0x70)), None);
    }

    #[test]
    fn sticky_tap_latches_then_applies_and_consumes() {
        let s = settings(true, false, false);
        let mut aids = InputAids::new();
        assert_eq!(
            aids.key_down(CTRL_VK, Modifiers::NONE, 0, &s),
            KeyDownOutcome::ModifierDown(Modifier::Control)
        );
        assert_eq!(
            aids.key_up(CTRL_VK, 50, &s),
            KeyUpOutcome::StickyTap(Modifier::Control, StickyState::Latched)
        );
        // Next key carries Ctrl even though the OS reports none.
        let KeyDownOutcome::Deliver(d) = aids.key_down(Key::Char('c'), Modifiers::NONE, 100, &s)
        else {
            panic!("expected delivery");
        };
        assert!(d.modifiers.ctrl && d.sticky_shortcut());
        aids.key_up(Key::Char('c'), 150, &s);
        // Latch consumed: the following key is plain again.
        let KeyDownOutcome::Deliver(d) = aids.key_down(Key::Char('v'), Modifiers::NONE, 200, &s)
        else {
            panic!("expected delivery");
        };
        assert!(!d.modifiers.ctrl && !d.sticky_any());
    }

    #[test]
    fn sticky_double_tap_locks_third_releases() {
        let s = settings(true, false, false);
        let mut aids = InputAids::new();
        for (t, want) in [
            (0, StickyState::Latched),
            (100, StickyState::Locked),
            (200, StickyState::Off),
        ] {
            aids.key_down(SHIFT_VK, Modifiers::NONE, t, &s);
            assert_eq!(
                aids.key_up(SHIFT_VK, t + 40, &s),
                KeyUpOutcome::StickyTap(Modifier::Shift, want)
            );
            if want == StickyState::Locked {
                // Locked survives consumption.
                let KeyDownOutcome::Deliver(d) =
                    aids.key_down(Key::Char('a'), Modifiers::NONE, t + 50, &s)
                else {
                    panic!("expected delivery");
                };
                assert!(d.modifiers.shift);
                aids.key_up(Key::Char('a'), t + 60, &s);
                assert_eq!(aids.sticky_state(Modifier::Shift), StickyState::Locked);
            }
        }
    }

    #[test]
    fn chord_does_not_latch() {
        let s = settings(true, false, false);
        let mut aids = InputAids::new();
        aids.key_down(CTRL_VK, Modifiers::NONE, 0, &s);
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let KeyDownOutcome::Deliver(d) = aids.key_down(Key::Char('c'), ctrl, 50, &s) else {
            panic!("expected delivery");
        };
        assert!(d.modifiers.ctrl && !d.sticky_any());
        aids.key_up(Key::Char('c'), 80, &s);
        assert_eq!(aids.key_up(CTRL_VK, 100, &s), KeyUpOutcome::None);
        assert!(!aids.sticky_any());
    }

    #[test]
    fn sticky_off_passes_everything_through() {
        let s = settings(false, false, false);
        let mut aids = InputAids::new();
        aids.key_down(CTRL_VK, Modifiers::NONE, 0, &s);
        assert_eq!(aids.key_up(CTRL_VK, 50, &s), KeyUpOutcome::None);
        let KeyDownOutcome::Deliver(d) = aids.key_down(Key::Char('c'), Modifiers::NONE, 100, &s)
        else {
            panic!("expected delivery");
        };
        assert!(!d.modifiers.ctrl);
    }

    #[test]
    fn slow_keys_hold_until_delay_then_deliver_once() {
        let s = settings(false, true, false);
        let mut aids = InputAids::new();
        assert_eq!(
            aids.key_down(Key::Char('a'), Modifiers::NONE, 0, &s),
            KeyDownOutcome::Pending
        );
        // Auto-repeat must not restart the timer.
        assert_eq!(
            aids.key_down(Key::Char('a'), Modifiers::NONE, 400, &s),
            KeyDownOutcome::Pending
        );
        assert!(aids.poll(499, &s).is_none());
        let d = aids.poll(500, &s).expect("matured");
        assert_eq!(d.key, Key::Char('a'));
        assert!(aids.poll(600, &s).is_none());
        aids.key_up(Key::Char('a'), 650, &s);
    }

    #[test]
    fn slow_keys_early_release_discards() {
        let s = settings(false, true, false);
        let mut aids = InputAids::new();
        aids.key_down(Key::Char('a'), Modifiers::NONE, 0, &s);
        assert_eq!(
            aids.key_up(Key::Char('a'), 200, &s),
            KeyUpOutcome::PendingCancelled(Key::Char('a'))
        );
        assert!(aids.poll(1000, &s).is_none());
        assert!(!aids.has_pending());
    }

    #[test]
    fn bounce_keys_suppress_fast_repeat_only() {
        let s = settings(false, false, true);
        let mut aids = InputAids::new();
        assert!(matches!(
            aids.key_down(Key::Char('a'), Modifiers::NONE, 0, &s),
            KeyDownOutcome::Deliver(_)
        ));
        aids.key_up(Key::Char('a'), 100, &s);
        // Re-press inside the 500ms window: suppressed.
        assert_eq!(
            aids.key_down(Key::Char('a'), Modifiers::NONE, 300, &s),
            KeyDownOutcome::Suppressed
        );
        aids.key_up(Key::Char('a'), 350, &s);
        // A different key is never bounce-suppressed.
        assert!(matches!(
            aids.key_down(Key::Char('b'), Modifiers::NONE, 400, &s),
            KeyDownOutcome::Deliver(_)
        ));
        aids.key_up(Key::Char('b'), 450, &s);
        // After the window (from the last release) it passes.
        assert!(matches!(
            aids.key_down(Key::Char('a'), Modifiers::NONE, 900, &s),
            KeyDownOutcome::Deliver(_)
        ));
    }

    #[test]
    fn slow_and_sticky_compose() {
        let s = settings(true, true, false);
        let mut aids = InputAids::new();
        aids.key_down(CTRL_VK, Modifiers::NONE, 0, &s);
        aids.key_up(CTRL_VK, 40, &s);
        assert_eq!(
            aids.key_down(Key::Char('n'), Modifiers::NONE, 100, &s),
            KeyDownOutcome::Pending
        );
        // Latch is consumed at delivery, not at press.
        assert_eq!(aids.sticky_state(Modifier::Control), StickyState::Latched);
        let d = aids.poll(600, &s).expect("matured");
        assert!(d.modifiers.ctrl && d.sticky_shortcut());
        assert_eq!(aids.sticky_state(Modifier::Control), StickyState::Off);
    }

    #[test]
    fn disabling_settings_clears_state() {
        let on = settings(true, true, false);
        let mut aids = InputAids::new();
        aids.key_down(CTRL_VK, Modifiers::NONE, 0, &on);
        aids.key_up(CTRL_VK, 40, &on);
        aids.key_down(Key::Char('a'), Modifiers::NONE, 100, &on);
        assert!(aids.sticky_any() && aids.has_pending());
        aids.settings_changed(&settings(false, false, false));
        assert!(!aids.sticky_any() && !aids.has_pending());
    }

    #[test]
    fn modifier_auto_repeat_still_latches_on_release() {
        // Holding Shift past the OS repeat delay used to clear
        // the tap candidate, so the release never latched.
        let s = settings(true, false, false);
        let mut aids = InputAids::new();
        aids.key_down(SHIFT_VK, Modifiers::NONE, 0, &s);
        aids.key_down(SHIFT_VK, Modifiers::NONE, 500, &s); // repeat
        aids.key_down(Key::Unknown(0xA1), Modifiers::NONE, 600, &s); // RShift too
        assert_eq!(
            aids.key_up(SHIFT_VK, 700, &s),
            KeyUpOutcome::StickyTap(Modifier::Shift, StickyState::Latched)
        );
    }

    #[test]
    fn two_different_modifiers_are_a_chord_not_taps() {
        let s = settings(true, false, false);
        let mut aids = InputAids::new();
        aids.key_down(CTRL_VK, Modifiers::NONE, 0, &s);
        aids.key_down(SHIFT_VK, Modifiers::NONE, 50, &s);
        assert_eq!(aids.key_up(SHIFT_VK, 100, &s), KeyUpOutcome::None);
        assert_eq!(aids.key_up(CTRL_VK, 150, &s), KeyUpOutcome::None);
        assert!(!aids.sticky_any());
        assert_eq!(aids.diagnose().held_modifiers, 0);
    }

    #[test]
    fn bounce_suppressed_key_held_down_stays_suppressed() {
        // Regression: the repeat path delivered a suppressed
        // press, so holding it defeated bounce keys.
        let s = settings(false, false, true);
        let mut aids = InputAids::new();
        assert!(matches!(
            aids.key_down(Key::Char('a'), Modifiers::NONE, 0, &s),
            KeyDownOutcome::Deliver(_)
        ));
        aids.key_up(Key::Char('a'), 100, &s);
        assert_eq!(
            aids.key_down(Key::Char('a'), Modifiers::NONE, 200, &s),
            KeyDownOutcome::Suppressed
        );
        // Held past the bounce window: repeats still suppressed
        // until the key is actually released and re-pressed.
        assert_eq!(
            aids.key_down(Key::Char('a'), Modifiers::NONE, 900, &s),
            KeyDownOutcome::Suppressed
        );
        aids.key_up(Key::Char('a'), 950, &s);
        assert!(matches!(
            aids.key_down(Key::Char('a'), Modifiers::NONE, 1000, &s),
            KeyDownOutcome::Deliver(_)
        ));
    }

    #[test]
    fn second_key_while_slow_pending_cannot_sneak_in_on_repeat() {
        let s = settings(false, true, false);
        let mut aids = InputAids::new();
        assert_eq!(
            aids.key_down(Key::Char('a'), Modifiers::NONE, 0, &s),
            KeyDownOutcome::Pending
        );
        assert_eq!(
            aids.key_down(Key::Char('b'), Modifiers::NONE, 100, &s),
            KeyDownOutcome::Suppressed
        );
        assert_eq!(
            aids.key_down(Key::Char('b'), Modifiers::NONE, 200, &s),
            KeyDownOutcome::Suppressed
        );
        let d = aids.poll(500, &s).expect("a matures");
        assert_eq!(d.key, Key::Char('a'));
        // b is still held and suppressed; release + re-press works.
        assert_eq!(
            aids.key_down(Key::Char('b'), Modifiers::NONE, 600, &s),
            KeyDownOutcome::Suppressed
        );
        aids.key_up(Key::Char('b'), 650, &s);
        aids.key_up(Key::Char('a'), 660, &s);
        assert_eq!(
            aids.key_down(Key::Char('b'), Modifiers::NONE, 700, &s),
            KeyDownOutcome::Pending
        );
    }

    #[test]
    fn hostile_key_codes_and_clocks_do_not_overflow() {
        assert_eq!(key_code(Key::Unknown(u32::MAX)), u32::MAX);
        let s = settings(false, true, true);
        let mut aids = InputAids::new();
        // Poll-probe arithmetic at the end of the clock.
        let _ = aids.key_down(Key::Char('a'), Modifiers::NONE, u64::MAX - 10, &s);
        let _ = aids.poll(u64::MAX, &s);
        // Down-set is bounded even if key-ups never arrive.
        let plain = settings(false, false, false);
        let mut aids = InputAids::new();
        for code in 0..500u32 {
            aids.key_down(
                Key::Unknown(0x9000 + code),
                Modifiers::NONE,
                code as u64,
                &plain,
            );
        }
        assert!(aids.diagnose().keys_down <= 64);
    }
}
