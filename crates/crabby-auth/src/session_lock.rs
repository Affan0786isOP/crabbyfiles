//! Fail-closed session-lock state machine (design subset for
//! Wayland `ext-session-lock-v1`; see `docs/LOCK_SCREEN.md` and
//! `docs/LOGIN_LOCK_INTEGRATION.md`).
//!
//! This is the *policy* half of a real lock, with no protocol or
//! credential code: it decides when Crabby may claim the session
//! is locked and when it may tell the compositor to unlock. The
//! rules that matter, enforced here so a future protocol client
//! cannot get them wrong ad hoc:
//!
//! - **Never claim locked before the compositor confirms.**
//!   `request_lock` only reaches [`LockState::Locking`]; the
//!   session is claimably locked only after the compositor's
//!   `locked` event ([`SessionLockMachine::on_compositor_locked`]).
//!   A lock *request* (logind/ScreenSaver, GNOME) is labelled
//!   [`LockBackend::RequestOnly`] and can never reach `Locked`
//!   through this machine — the OS owns that surface.
//! - **Unlock only after fresh verification.** The single path to
//!   [`LockState::Unlocking`] (the only state where
//!   [`SessionLockMachine::may_unlock`] is true) is a successful
//!   verification carrying the current generation token. Failure,
//!   backend-unavailable, hotplug, or a stale token all leave the
//!   session locked.
//! - **Every output covered.** Lock surfaces must cover all
//!   outputs, including hotplugged ones: an output appearing
//!   while locked is uncovered until its surface is configured,
//!   and verification cannot *complete* into an unlock while an
//!   output is uncovered (the compositor blanks it, but Crabby
//!   must not unlock into a half-covered state it mis-modelled).
//! - **Compositor `finished` ends the lock honestly.** If the
//!   compositor finishes the lock before confirming (denied) or
//!   after (it unlocked), the machine reports `Unlocked` and the
//!   caller must destroy the lock objects — never keep drawing a
//!   fake lock over an unlocked session.
//! - **Crash stays locked is the compositor's guarantee**, not
//!   this machine's: with ext-session-lock the compositor keeps
//!   the session locked if the lock client dies. This machine
//!   only guarantees Crabby itself never *asks* to unlock except
//!   through the path above.

use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockBackend {
    /// `ext-session-lock-v1` (wlroots/KWin): compositor-enforced.
    ExtSessionLock,
    /// logind `Lock()` / `org.freedesktop.ScreenSaver` (GNOME):
    /// a request to the OS, which owns the real lock surface.
    /// Crabby must label it as such and never draw its own.
    RequestOnly,
    /// No lock mechanism: preview only, session NOT locked.
    Unavailable,
}

impl LockBackend {
    pub fn label(self) -> &'static str {
        match self {
            LockBackend::ExtSessionLock => "Session lock (compositor-enforced)",
            LockBackend::RequestOnly => "Lock requested from the system",
            LockBackend::Unavailable => "Lock screen preview - session NOT locked",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockState {
    Unlocked,
    /// Lock requested from the compositor, not yet confirmed.
    /// Must not be presented as locked.
    Locking,
    /// Compositor confirmed: session is locked.
    Locked,
    /// Locked, credential verification in flight.
    Verifying,
    /// Verification succeeded: caller may send unlock+destroy.
    Unlocking,
    /// Something failed while the compositor holds the lock
    /// (e.g. surface creation error). Still locked; recovery is
    /// re-cover outputs / verify, never unlock.
    FailedLocked,
}

/// Opaque token binding a verification result to the lock
/// generation that started it. A result from before a relock or
/// hotplug is stale and must not unlock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifyToken(u64);

#[derive(Clone, Debug)]
pub struct SessionLockMachine {
    backend: LockBackend,
    state: LockState,
    outputs: BTreeSet<u32>,
    covered: BTreeSet<u32>,
    generation: u64,
}

impl SessionLockMachine {
    pub fn new(backend: LockBackend) -> Self {
        SessionLockMachine {
            backend,
            state: LockState::Unlocked,
            outputs: BTreeSet::new(),
            covered: BTreeSet::new(),
            generation: 0,
        }
    }

    pub fn backend(&self) -> LockBackend {
        self.backend
    }
    pub fn state(&self) -> LockState {
        self.state
    }
    /// True only once the compositor has confirmed the lock.
    pub fn is_locked_claimable(&self) -> bool {
        matches!(
            self.state,
            LockState::Locked | LockState::Verifying | LockState::FailedLocked
        )
    }
    /// The only state in which the caller may tell the
    /// compositor to unlock.
    pub fn may_unlock(&self) -> bool {
        self.state == LockState::Unlocking
    }
    pub fn uncovered_outputs(&self) -> Vec<u32> {
        self.outputs.difference(&self.covered).copied().collect()
    }
    pub fn all_outputs_covered(&self) -> bool {
        !self.outputs.is_empty() && self.outputs.is_subset(&self.covered)
    }

    /// Begin locking over `outputs` (compositor output ids).
    /// Returns false (no state change) when this backend cannot
    /// lock or a lock is already in progress/held.
    pub fn request_lock(&mut self, outputs: impl IntoIterator<Item = u32>) -> bool {
        if self.backend != LockBackend::ExtSessionLock || self.state != LockState::Unlocked {
            return false;
        }
        self.outputs = outputs.into_iter().collect();
        if self.outputs.is_empty() {
            return false;
        }
        self.covered.clear();
        self.generation = self.generation.wrapping_add(1);
        self.state = LockState::Locking;
        true
    }

    /// Compositor `ext_session_lock_v1.locked` event.
    pub fn on_compositor_locked(&mut self) -> bool {
        if self.state != LockState::Locking {
            return false;
        }
        self.state = LockState::Locked;
        true
    }

    /// Compositor `finished` event: the lock is over (denied
    /// before confirmation, or the compositor unlocked). Caller
    /// destroys lock surfaces/objects; UI must stop claiming a
    /// lock immediately.
    pub fn on_compositor_finished(&mut self) {
        self.state = LockState::Unlocked;
        self.covered.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    /// A lock surface for `output` is configured and committed.
    pub fn mark_output_covered(&mut self, output: u32) -> bool {
        if !matches!(
            self.state,
            LockState::Locking | LockState::Locked | LockState::FailedLocked
        ) || !self.outputs.contains(&output)
        {
            return false;
        }
        self.covered.insert(output);
        if self.state == LockState::FailedLocked && self.all_outputs_covered() {
            self.state = LockState::Locked;
        }
        true
    }

    /// Output hotplugged. While locking/locked it starts
    /// uncovered; during verification it invalidates the attempt
    /// (generation bump) and returns to `Locked`.
    pub fn on_output_added(&mut self, output: u32) {
        if self.state == LockState::Unlocked || self.state == LockState::Unlocking {
            self.outputs.insert(output);
            return;
        }
        self.outputs.insert(output);
        self.covered.remove(&output);
        if self.state == LockState::Verifying {
            self.generation = self.generation.wrapping_add(1);
            self.state = LockState::Locked;
        }
    }

    pub fn on_output_removed(&mut self, output: u32) {
        self.outputs.remove(&output);
        self.covered.remove(&output);
    }

    /// Surface/protocol failure while the compositor holds (or
    /// is taking) the lock: stay locked, surface the failure.
    pub fn on_surface_failure(&mut self) {
        if matches!(
            self.state,
            LockState::Locking | LockState::Locked | LockState::Verifying
        ) {
            self.generation = self.generation.wrapping_add(1);
            self.state = LockState::FailedLocked;
        }
    }

    /// Start credential verification. Only from confirmed
    /// `Locked` with every output covered.
    pub fn begin_verify(&mut self) -> Option<VerifyToken> {
        if self.state != LockState::Locked || !self.all_outputs_covered() {
            return None;
        }
        self.state = LockState::Verifying;
        Some(VerifyToken(self.generation))
    }

    /// Verification outcome. Success unlocks only with the
    /// current token, still verifying, still fully covered.
    /// Anything else leaves the session locked.
    pub fn on_verify_result(&mut self, token: VerifyToken, outcome: super::AuthOutcome) -> bool {
        if self.state != LockState::Verifying || token.0 != self.generation {
            return false;
        }
        match outcome {
            super::AuthOutcome::Accepted if self.all_outputs_covered() => {
                self.state = LockState::Unlocking;
                true
            }
            // Rejected, backend unavailable, or accepted-but-
            // uncovered: remain locked (fail closed). The
            // unavailable case is not a wrong credential; the
            // caller must not apply lockout penalty for it.
            _ => {
                self.state = LockState::Locked;
                false
            }
        }
    }

    /// Caller sent unlock+destroy and tore the lock down.
    pub fn on_unlocked(&mut self) {
        if self.state == LockState::Unlocking {
            self.state = LockState::Unlocked;
            self.covered.clear();
            self.generation = self.generation.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AuthOutcome;

    fn locked_machine() -> SessionLockMachine {
        let mut m = SessionLockMachine::new(LockBackend::ExtSessionLock);
        assert!(m.request_lock([1, 2]));
        assert!(!m.is_locked_claimable(), "request is not a lock");
        assert!(m.on_compositor_locked());
        assert!(m.is_locked_claimable());
        assert!(m.mark_output_covered(1));
        assert!(m.mark_output_covered(2));
        m
    }

    #[test]
    fn unlock_only_after_fresh_successful_verify() {
        let mut m = locked_machine();
        assert!(!m.may_unlock());
        let token = m.begin_verify().unwrap();
        assert!(m.is_locked_claimable(), "verifying is still locked");
        assert!(!m.on_verify_result(token, AuthOutcome::Rejected));
        assert_eq!(m.state(), LockState::Locked);
        // Backend unavailable: still locked, no unlock.
        let token = m.begin_verify().unwrap();
        assert!(!m.on_verify_result(token, AuthOutcome::BackendUnavailable));
        assert_eq!(m.state(), LockState::Locked);
        // Success: the one path to may_unlock.
        let token = m.begin_verify().unwrap();
        assert!(m.on_verify_result(token, AuthOutcome::Accepted));
        assert!(m.may_unlock());
        m.on_unlocked();
        assert_eq!(m.state(), LockState::Unlocked);
    }

    #[test]
    fn stale_token_and_hotplug_cannot_unlock() {
        let mut m = locked_machine();
        let stale = m.begin_verify().unwrap();
        // Hotplug mid-verify invalidates the attempt.
        m.on_output_added(3);
        assert_eq!(m.state(), LockState::Locked);
        assert_eq!(m.uncovered_outputs(), vec![3]);
        assert!(!m.on_verify_result(stale, AuthOutcome::Accepted));
        assert!(!m.may_unlock());
        // Cannot even begin until the new output is covered.
        assert!(m.begin_verify().is_none());
        assert!(m.mark_output_covered(3));
        let token = m.begin_verify().unwrap();
        assert!(!m.on_verify_result(stale, AuthOutcome::Accepted));
        assert!(m.on_verify_result(token, AuthOutcome::Accepted));
    }

    #[test]
    fn request_only_and_unavailable_never_claim_locked() {
        for backend in [LockBackend::RequestOnly, LockBackend::Unavailable] {
            let mut m = SessionLockMachine::new(backend);
            assert!(!m.request_lock([1]));
            assert!(!m.on_compositor_locked());
            assert!(!m.is_locked_claimable());
            assert!(m.begin_verify().is_none());
        }
        assert!(LockBackend::Unavailable.label().contains("NOT locked"));
    }

    #[test]
    fn finished_and_failure_are_honest() {
        // Denied before confirmation: back to unlocked, no claim.
        let mut m = SessionLockMachine::new(LockBackend::ExtSessionLock);
        assert!(m.request_lock([1]));
        m.on_compositor_finished();
        assert_eq!(m.state(), LockState::Unlocked);
        assert!(!m.is_locked_claimable());
        // Failure while held: still locked until re-covered.
        let mut m = locked_machine();
        m.on_surface_failure();
        assert_eq!(m.state(), LockState::FailedLocked);
        assert!(m.is_locked_claimable());
        assert!(m.begin_verify().is_none());
        // Re-covering all outputs recovers to Locked. (Covered
        // set was retained; marking again is idempotent, and the
        // last mark flips FailedLocked -> Locked.)
        assert!(m.mark_output_covered(1));
        assert_eq!(m.state(), LockState::Locked);
        // Empty output set cannot lock.
        let mut m = SessionLockMachine::new(LockBackend::ExtSessionLock);
        assert!(!m.request_lock([]));
        assert_eq!(m.state(), LockState::Unlocked);
    }
}
