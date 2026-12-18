//! Quick-settings tile state reconciliation and conflict policy.
//!
//! Three sources routinely disagree about a tile: what the user
//! asked for (desired), what the backend last reported
//! (observed), and what a schedule or system constraint imposes
//! (airplane mode over radios, a DND schedule over a manual
//! toggle, a missing adapter over everything). This module is a
//! pure planner that reconciles those inputs into one honest
//! display state per tile plus an ordered, idempotent list of
//! corrective actions. It executes nothing: actions are plans
//! for the existing backend executor, which remains responsible
//! for allowlisted commands and for reporting real outcomes.
//!
//! Conflict rules, highest first:
//! 1. Unavailable hardware/backend wins over every request; the
//!    tile shows unavailable, never a guessed on/off.
//! 2. Airplane mode, when effectively on, forces Wi-Fi and
//!    Bluetooth display off and blocks turning them on, without
//!    destroying the user's remembered radio preferences (they
//!    return when airplane mode turns off).
//! 3. A fresh manual choice beats a schedule until the schedule's
//!    next boundary; a stale manual choice does not.
//! 4. Observed state that is stale or unknown is shown as
//!    unknown/stale, and reconciliation asks for a re-probe
//!    instead of issuing a blind corrective toggle.
//! 5. Slider drift within tolerance is ignored; larger drift
//!    plans one corrective set to the desired value, clamped to
//!    the slider's safe range.

use crate::model::{QuickState, Slider, Toggle};

/// Hard cap on tile observations considered.
pub const MAX_TILE_OBSERVATIONS: usize = 64;
/// Observations older than this are stale by default.
pub const DEFAULT_STALE_AFTER_SECS: u64 = 120;
/// Default slider drift tolerance, in percentage points.
pub const DEFAULT_SLIDER_TOLERANCE: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservedState {
    On,
    Off,
    /// Backend answered but could not determine the state.
    Unknown,
    /// No adapter/backend for this tile on this machine.
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileSource {
    Manual,
    Schedule,
    SystemConstraint,
    BackendProbe,
    RestoredPreference,
}

impl TileSource {
    /// Higher wins when two fresh desired-states conflict.
    /// System constraints are handled separately (airplane), so
    /// this ranks user-intent sources only.
    pub fn priority(self) -> u8 {
        match self {
            TileSource::Manual => 4,
            TileSource::Schedule => 3,
            TileSource::RestoredPreference => 2,
            TileSource::BackendProbe => 1,
            TileSource::SystemConstraint => 5,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileObservation {
    pub toggle: Toggle,
    pub observed: ObservedState,
    /// What the user/schedule wants, when expressed.
    pub desired: Option<bool>,
    pub desired_source: TileSource,
    /// Seconds since the desired value was expressed.
    pub desired_age_secs: u64,
    /// Seconds since the observed value was probed.
    pub observed_age_secs: u64,
    /// Remembered preference to restore when a constraint lifts
    /// (e.g. Wi-Fi was on before airplane mode).
    pub remembered: Option<bool>,
}

impl TileObservation {
    pub fn new(toggle: Toggle, observed: ObservedState) -> Self {
        TileObservation {
            toggle,
            observed,
            desired: None,
            desired_source: TileSource::BackendProbe,
            desired_age_secs: 0,
            observed_age_secs: 0,
            remembered: None,
        }
    }
    pub fn desired(mut self, on: bool, source: TileSource, age_secs: u64) -> Self {
        self.desired = Some(on);
        self.desired_source = source;
        self.desired_age_secs = age_secs;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SliderObservation {
    pub slider: Slider,
    /// Desired percent, when expressed (clamped on use).
    pub desired_percent: Option<i32>,
    /// Observed percent; `None` means unavailable/unknown.
    pub observed_percent: Option<i32>,
    pub observed_age_secs: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReconcileConfig {
    pub stale_after_secs: u64,
    /// A manual choice older than this no longer beats a
    /// schedule (the schedule's next boundary has passed).
    pub manual_override_secs: u64,
    pub slider_tolerance: u8,
}

impl Default for ReconcileConfig {
    fn default() -> Self {
        ReconcileConfig {
            stale_after_secs: DEFAULT_STALE_AFTER_SECS,
            manual_override_secs: 12 * 60 * 60,
            slider_tolerance: DEFAULT_SLIDER_TOLERANCE,
        }
    }
}

impl ReconcileConfig {
    pub fn normalized(self) -> Self {
        ReconcileConfig {
            stale_after_secs: self.stale_after_secs.min(24 * 60 * 60),
            manual_override_secs: self.manual_override_secs.min(7 * 24 * 60 * 60),
            slider_tolerance: self.slider_tolerance.min(25),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayState {
    On,
    Off,
    /// Forced off by airplane mode; remembered preference kept.
    BlockedByAirplane,
    Unknown,
    Stale,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileReconciliation {
    pub toggle: Toggle,
    pub display: DisplayState,
    /// Effective desired value after conflict policy, if any.
    pub effective_desired: Option<bool>,
    /// Preference to restore when a blocking constraint lifts.
    pub restore_when_unblocked: Option<bool>,
    pub reasons: Vec<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileAction {
    /// Ask the backend to set a toggle (plan+confirm upstream).
    SetToggle {
        toggle: Toggle,
        on: bool,
    },
    /// Ask the backend to set a slider percent (already clamped).
    SetSlider {
        slider: Slider,
        percent: u8,
    },
    /// Re-probe a tile whose observed state is stale/unknown
    /// before deciding anything corrective.
    Reprobe {
        toggle: Toggle,
    },
    ReprobeSlider {
        slider: Slider,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconcilePlan {
    pub tiles: Vec<TileReconciliation>,
    pub actions: Vec<ReconcileAction>,
    pub dropped_observations: usize,
    /// True when no corrective action is possible or needed.
    /// A radio blocked by airplane with a remembered "on"
    /// preference counts as settled (nothing can act until the
    /// constraint lifts); stale/unknown/unavailable-with-desired
    /// do not.
    pub settled: bool,
}

fn is_radio(t: Toggle) -> bool {
    matches!(t, Toggle::Wifi | Toggle::Bluetooth)
}

/// Resolve one tile's effective desired value from possibly two
/// competing expressions (manual vs schedule). `competing` is a
/// second observation for the same toggle, when present.
fn effective_desired(
    cfg: &ReconcileConfig,
    primary: &TileObservation,
    competing: Option<&TileObservation>,
) -> (Option<bool>, Option<&'static str>) {
    let Some(other) = competing else {
        return (primary.desired, None);
    };
    match (primary.desired, other.desired) {
        (None, d) => (d, None),
        (d, None) => (d, None),
        (Some(a), Some(b)) if a == b => (Some(a), None),
        (Some(a), Some(b)) => {
            // Manual vs schedule gets the override-window rule;
            // everything else falls to source priority, then
            // freshness, then the primary (stable).
            let (manual, manual_val, sched_val) = if primary.desired_source == TileSource::Manual
                && other.desired_source == TileSource::Schedule
            {
                (primary, a, b)
            } else if other.desired_source == TileSource::Manual
                && primary.desired_source == TileSource::Schedule
            {
                (other, b, a)
            } else {
                let winner = if other.desired_source.priority() > primary.desired_source.priority()
                    || (other.desired_source.priority() == primary.desired_source.priority()
                        && other.desired_age_secs < primary.desired_age_secs)
                {
                    b
                } else {
                    a
                };
                return (Some(winner), Some("desired-conflict-by-priority"));
            };
            if manual.desired_age_secs <= cfg.manual_override_secs {
                (Some(manual_val), Some("manual-overrides-schedule"))
            } else {
                (Some(sched_val), Some("manual-override-expired"))
            }
        }
    }
}

/// Reconcile toggle and slider observations into display states
/// and an ordered corrective-action plan. Ordering: airplane
/// first (it gates radios), then other toggles in `Toggle::ALL`
/// order, then sliders, then re-probes. Applying the plan and
/// re-running with the resulting observed state yields no
/// further set actions (idempotent).
pub fn reconcile(
    config: ReconcileConfig,
    tiles: &[TileObservation],
    sliders: &[SliderObservation],
) -> ReconcilePlan {
    let cfg = config.normalized();
    let considered = tiles.len().min(MAX_TILE_OBSERVATIONS);
    let dropped = tiles.len() - considered;
    let tiles = &tiles[..considered];

    // Group by toggle: freshest observed wins as primary; a
    // second distinct desired expression becomes the competitor.
    let mut primaries: Vec<&TileObservation> = Vec::new();
    let mut competitors: Vec<(Toggle, &TileObservation)> = Vec::new();
    for obs in tiles {
        match primaries.iter_mut().find(|p| p.toggle == obs.toggle) {
            None => primaries.push(obs),
            Some(slot) => {
                if obs.observed_age_secs < slot.observed_age_secs {
                    competitors.push((obs.toggle, *slot));
                    *slot = obs;
                } else {
                    competitors.push((obs.toggle, obs));
                }
            }
        }
    }

    // Airplane effective state gates radios. Unknown/unavailable
    // airplane does not block radios (no positive evidence), but
    // is itself displayed honestly.
    let airplane_on = primaries
        .iter()
        .find(|p| p.toggle == Toggle::Airplane)
        .map(|p| {
            let comp = competitors
                .iter()
                .find(|(t, _)| *t == Toggle::Airplane)
                .map(|(_, o)| *o);
            let (desired, _) = effective_desired(&cfg, p, comp);
            match desired {
                Some(on) => on && p.observed != ObservedState::Unavailable,
                None => p.observed == ObservedState::On,
            }
        })
        .unwrap_or(false);

    let mut reconciled: Vec<TileReconciliation> = Vec::new();
    let mut set_actions: Vec<ReconcileAction> = Vec::new();
    let mut reprobes: Vec<ReconcileAction> = Vec::new();
    let mut settled = true;

    for toggle in Toggle::ALL {
        let Some(obs) = primaries.iter().find(|p| p.toggle == toggle) else {
            continue;
        };
        let comp = competitors
            .iter()
            .find(|(t, _)| *t == toggle)
            .map(|(_, o)| *o);
        let (desired, conflict_reason) = effective_desired(&cfg, obs, comp);
        let mut reasons: Vec<&'static str> = Vec::new();
        if let Some(r) = conflict_reason {
            reasons.push(r);
        }
        let stale = obs.observed_age_secs > cfg.stale_after_secs;

        let (display, restore) = if obs.observed == ObservedState::Unavailable {
            reasons.push("backend-unavailable");
            if desired.is_some() {
                settled = false;
            }
            (DisplayState::Unavailable, obs.remembered)
        } else if is_radio(toggle) && airplane_on {
            reasons.push("blocked-by-airplane");
            // Remember what to restore: explicit remembered
            // preference, else desired, else observed-on.
            let restore = obs
                .remembered
                .or(desired)
                .or(Some(obs.observed == ObservedState::On));
            (DisplayState::BlockedByAirplane, restore)
        } else if obs.observed == ObservedState::Unknown {
            reasons.push("observed-unknown");
            settled = false;
            reprobes.push(ReconcileAction::Reprobe { toggle });
            (DisplayState::Unknown, obs.remembered)
        } else if stale {
            reasons.push("observed-stale");
            settled = false;
            reprobes.push(ReconcileAction::Reprobe { toggle });
            (DisplayState::Stale, obs.remembered)
        } else {
            (
                if obs.observed == ObservedState::On {
                    DisplayState::On
                } else {
                    DisplayState::Off
                },
                obs.remembered,
            )
        };

        // Corrective set only on fresh, known, unblocked state.
        if matches!(display, DisplayState::On | DisplayState::Off) {
            if let Some(want) = desired {
                let is_on = display == DisplayState::On;
                if want != is_on {
                    settled = false;
                    reasons.push("desired-differs-from-observed");
                    set_actions.push(ReconcileAction::SetToggle { toggle, on: want });
                }
            }
        } else if display == DisplayState::BlockedByAirplane && desired == Some(true) {
            // Blocked desire is not "unsettled" churn: no action
            // is possible until airplane lifts, and the restore
            // preference already captures the intent.
            reasons.push("desired-deferred-until-airplane-off");
        }

        reconciled.push(TileReconciliation {
            toggle,
            display,
            effective_desired: desired,
            restore_when_unblocked: restore,
            reasons,
        });
    }

    // Sliders: clamp desired, tolerate small drift, re-probe
    // unknown/stale instead of guessing.
    let mut slider_actions: Vec<ReconcileAction> = Vec::new();
    let mut seen_sliders: Vec<Slider> = Vec::new();
    let mut dropped = dropped;
    for s in sliders.iter().take(MAX_TILE_OBSERVATIONS) {
        // One observation per slider; duplicates would plan
        // competing sets for the same control.
        if seen_sliders.contains(&s.slider) {
            dropped += 1;
            continue;
        }
        seen_sliders.push(s.slider);
        let Some(desired_raw) = s.desired_percent else {
            continue;
        };
        let desired = s.slider.clamp(desired_raw);
        match s.observed_percent {
            None => {
                settled = false;
                reprobes.push(ReconcileAction::ReprobeSlider { slider: s.slider });
            }
            Some(_) if s.observed_age_secs > cfg.stale_after_secs => {
                settled = false;
                reprobes.push(ReconcileAction::ReprobeSlider { slider: s.slider });
            }
            Some(observed_raw) => {
                let observed = s.slider.clamp(observed_raw);
                let drift = desired.abs_diff(observed);
                if drift > cfg.slider_tolerance {
                    settled = false;
                    slider_actions.push(ReconcileAction::SetSlider {
                        slider: s.slider,
                        percent: desired,
                    });
                }
            }
        }
    }

    // Airplane set action first so radios are gated/ungated
    // before any radio action in the same plan.
    set_actions.sort_by_key(|a| match a {
        ReconcileAction::SetToggle {
            toggle: Toggle::Airplane,
            ..
        } => 0,
        _ => 1,
    });
    let mut actions = set_actions;
    actions.extend(slider_actions);
    actions.extend(reprobes);
    if !actions.is_empty() {
        settled = false;
    }

    ReconcilePlan {
        tiles: reconciled,
        actions,
        dropped_observations: dropped,
        settled,
    }
}

/// Whether turning `toggle` on is currently allowed, for UI
/// enablement. Radios are disallowed while airplane is on;
/// unavailable tiles are disallowed with an honest reason.
pub fn can_turn_on(plan: &ReconcilePlan, toggle: Toggle) -> (bool, Option<&'static str>) {
    match plan.tiles.iter().find(|t| t.toggle == toggle) {
        None => (false, Some("tile-not-present")),
        Some(t) => match t.display {
            DisplayState::Unavailable => (false, Some("backend-unavailable")),
            DisplayState::BlockedByAirplane => (false, Some("blocked-by-airplane")),
            _ => (true, None),
        },
    }
}

// ------------------------------------------------------------------
// Bridges to the existing quick-settings model.
// ------------------------------------------------------------------

/// Desired-state observations from the model state. Observed is
/// honestly `Unknown`: `QuickState` records intent/last-known
/// values, not a fresh backend probe, so reconciling these
/// alone plans re-probes rather than blind toggles. Overlay
/// real probe results (same toggle, fresher observed age) to
/// get corrective actions.
pub fn desired_observations(
    state: &QuickState,
    source: TileSource,
    desired_age_secs: u64,
) -> Vec<TileObservation> {
    Toggle::ALL
        .into_iter()
        .map(|t| {
            TileObservation::new(t, ObservedState::Unknown).desired(
                state.get(t),
                source,
                desired_age_secs,
            )
        })
        .collect()
}

/// Desired slider observations from the model state, observed
/// unknown for the same honesty reason as
/// [`desired_observations`].
pub fn desired_slider_observations(state: &QuickState) -> Vec<SliderObservation> {
    [Slider::Brightness, Slider::Volume]
        .into_iter()
        .map(|s| SliderObservation {
            slider: s,
            desired_percent: Some(i32::from(state.slider(s))),
            observed_percent: None,
            observed_age_secs: 0,
        })
        .collect()
}

/// Project what the model state would look like if the plan's
/// set actions were applied, for preview. This does **not**
/// claim the backend applied anything; re-probes are ignored
/// and cross-toggle invariants are repaired (airplane on
/// forces radios off, remembering them for restore).
pub fn project_state(state: &QuickState, plan: &ReconcilePlan) -> QuickState {
    let mut out = state.clone();
    for action in &plan.actions {
        match *action {
            ReconcileAction::SetToggle { toggle, on } => {
                out.set_persisted_toggle(toggle, on);
            }
            ReconcileAction::SetSlider { slider, percent } => {
                out.set_persisted_slider(slider, percent);
            }
            ReconcileAction::Reprobe { .. } | ReconcileAction::ReprobeSlider { .. } => {}
        }
    }
    out.repair_invariants();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(t: Toggle, state: ObservedState) -> TileObservation {
        TileObservation::new(t, state)
    }
    fn cfg() -> ReconcileConfig {
        ReconcileConfig::default()
    }
    fn tile(plan: &ReconcilePlan, t: Toggle) -> &TileReconciliation {
        plan.tiles.iter().find(|x| x.toggle == t).unwrap()
    }

    #[test]
    fn settled_when_desired_matches_observed() {
        let tiles = [obs(Toggle::Wifi, ObservedState::On).desired(true, TileSource::Manual, 0)];
        let plan = reconcile(cfg(), &tiles, &[]);
        assert!(plan.settled);
        assert!(plan.actions.is_empty());
        assert_eq!(tile(&plan, Toggle::Wifi).display, DisplayState::On);
    }

    #[test]
    fn mismatch_plans_one_set_action() {
        let tiles =
            [obs(Toggle::Bluetooth, ObservedState::Off).desired(true, TileSource::Manual, 0)];
        let plan = reconcile(cfg(), &tiles, &[]);
        assert!(!plan.settled);
        assert_eq!(
            plan.actions,
            vec![ReconcileAction::SetToggle {
                toggle: Toggle::Bluetooth,
                on: true
            }]
        );
    }

    #[test]
    fn unavailable_wins_over_desired_and_plans_nothing() {
        let tiles =
            [obs(Toggle::Wifi, ObservedState::Unavailable).desired(true, TileSource::Manual, 0)];
        let plan = reconcile(cfg(), &tiles, &[]);
        assert_eq!(tile(&plan, Toggle::Wifi).display, DisplayState::Unavailable);
        assert!(plan.actions.is_empty());
        assert!(!plan.settled);
        assert_eq!(
            can_turn_on(&plan, Toggle::Wifi),
            (false, Some("backend-unavailable"))
        );
    }

    #[test]
    fn airplane_blocks_radios_and_remembers_preference() {
        let mut wifi = obs(Toggle::Wifi, ObservedState::On).desired(true, TileSource::Manual, 0);
        wifi.remembered = Some(true);
        let tiles = [
            obs(Toggle::Airplane, ObservedState::On),
            wifi,
            obs(Toggle::Bluetooth, ObservedState::Off).desired(true, TileSource::Manual, 0),
        ];
        let plan = reconcile(cfg(), &tiles, &[]);
        assert_eq!(
            tile(&plan, Toggle::Wifi).display,
            DisplayState::BlockedByAirplane
        );
        assert_eq!(tile(&plan, Toggle::Wifi).restore_when_unblocked, Some(true));
        assert_eq!(
            tile(&plan, Toggle::Bluetooth).restore_when_unblocked,
            Some(true)
        );
        // No futile radio set actions while blocked.
        assert!(plan.actions.is_empty(), "{:?}", plan.actions);
        assert_eq!(can_turn_on(&plan, Toggle::Wifi).0, false);
    }

    #[test]
    fn airplane_desired_on_blocks_even_before_probe_confirms() {
        let tiles = [
            obs(Toggle::Airplane, ObservedState::Off).desired(true, TileSource::Manual, 0),
            obs(Toggle::Wifi, ObservedState::On),
        ];
        let plan = reconcile(cfg(), &tiles, &[]);
        assert_eq!(
            tile(&plan, Toggle::Wifi).display,
            DisplayState::BlockedByAirplane
        );
        assert_eq!(
            plan.actions[0],
            ReconcileAction::SetToggle {
                toggle: Toggle::Airplane,
                on: true
            }
        );
    }

    #[test]
    fn unknown_airplane_does_not_block_radios() {
        let tiles = [
            obs(Toggle::Airplane, ObservedState::Unknown),
            obs(Toggle::Wifi, ObservedState::On),
        ];
        let plan = reconcile(cfg(), &tiles, &[]);
        assert_eq!(tile(&plan, Toggle::Wifi).display, DisplayState::On);
        assert_eq!(tile(&plan, Toggle::Airplane).display, DisplayState::Unknown);
    }

    #[test]
    fn stale_or_unknown_observed_reprobes_instead_of_toggling() {
        let mut stale = obs(Toggle::Wifi, ObservedState::Off).desired(true, TileSource::Manual, 0);
        stale.observed_age_secs = DEFAULT_STALE_AFTER_SECS + 1;
        let plan = reconcile(cfg(), &[stale], &[]);
        assert_eq!(tile(&plan, Toggle::Wifi).display, DisplayState::Stale);
        assert_eq!(
            plan.actions,
            vec![ReconcileAction::Reprobe {
                toggle: Toggle::Wifi
            }]
        );
        let unknown =
            obs(Toggle::Wifi, ObservedState::Unknown).desired(true, TileSource::Manual, 0);
        let plan = reconcile(cfg(), &[unknown], &[]);
        assert_eq!(
            plan.actions,
            vec![ReconcileAction::Reprobe {
                toggle: Toggle::Wifi
            }]
        );
    }

    #[test]
    fn fresh_manual_beats_schedule_stale_manual_does_not() {
        let manual =
            obs(Toggle::DoNotDisturb, ObservedState::Off).desired(false, TileSource::Manual, 60);
        let schedule =
            obs(Toggle::DoNotDisturb, ObservedState::Off).desired(true, TileSource::Schedule, 60);
        let plan = reconcile(cfg(), &[manual.clone(), schedule.clone()], &[]);
        assert_eq!(
            tile(&plan, Toggle::DoNotDisturb).effective_desired,
            Some(false)
        );
        assert!(tile(&plan, Toggle::DoNotDisturb)
            .reasons
            .contains(&"manual-overrides-schedule"));

        let old_manual = obs(Toggle::DoNotDisturb, ObservedState::Off).desired(
            false,
            TileSource::Manual,
            cfg().manual_override_secs + 1,
        );
        let plan = reconcile(cfg(), &[old_manual, schedule], &[]);
        assert_eq!(
            tile(&plan, Toggle::DoNotDisturb).effective_desired,
            Some(true)
        );
        assert!(tile(&plan, Toggle::DoNotDisturb)
            .reasons
            .contains(&"manual-override-expired"));
    }

    #[test]
    fn priority_breaks_non_manual_conflicts() {
        let restored = obs(Toggle::NightLight, ObservedState::Off).desired(
            false,
            TileSource::RestoredPreference,
            0,
        );
        let schedule =
            obs(Toggle::NightLight, ObservedState::Off).desired(true, TileSource::Schedule, 999);
        let plan = reconcile(cfg(), &[restored, schedule], &[]);
        assert_eq!(
            tile(&plan, Toggle::NightLight).effective_desired,
            Some(true)
        );
    }

    #[test]
    fn duplicate_observations_keep_freshest_probe() {
        let mut old = obs(Toggle::DarkMode, ObservedState::Off);
        old.observed_age_secs = 100;
        let mut fresh = obs(Toggle::DarkMode, ObservedState::On);
        fresh.observed_age_secs = 1;
        let plan = reconcile(cfg(), &[old, fresh], &[]);
        assert_eq!(plan.tiles.len(), 1);
        assert_eq!(tile(&plan, Toggle::DarkMode).display, DisplayState::On);
    }

    #[test]
    fn slider_drift_tolerance_and_clamping() {
        let within = SliderObservation {
            slider: Slider::Brightness,
            desired_percent: Some(51),
            observed_percent: Some(50),
            observed_age_secs: 0,
        };
        let plan = reconcile(cfg(), &[], &[within]);
        assert!(plan.settled && plan.actions.is_empty());

        let hostile = SliderObservation {
            slider: Slider::Brightness,
            desired_percent: Some(-500),
            observed_percent: Some(90),
            observed_age_secs: 0,
        };
        let plan = reconcile(cfg(), &[], &[hostile]);
        // Brightness floor is 5, never a black panel.
        assert_eq!(
            plan.actions,
            vec![ReconcileAction::SetSlider {
                slider: Slider::Brightness,
                percent: 5
            }]
        );
    }

    #[test]
    fn slider_unknown_or_stale_reprobes() {
        for s in [
            SliderObservation {
                slider: Slider::Volume,
                desired_percent: Some(40),
                observed_percent: None,
                observed_age_secs: 0,
            },
            SliderObservation {
                slider: Slider::Volume,
                desired_percent: Some(40),
                observed_percent: Some(10),
                observed_age_secs: DEFAULT_STALE_AFTER_SECS + 1,
            },
        ] {
            let plan = reconcile(cfg(), &[], &[s]);
            assert_eq!(
                plan.actions,
                vec![ReconcileAction::ReprobeSlider {
                    slider: Slider::Volume
                }]
            );
        }
    }

    #[test]
    fn idempotent_after_applying_plan() {
        let tiles = [obs(Toggle::Wifi, ObservedState::Off).desired(true, TileSource::Manual, 0)];
        let plan = reconcile(cfg(), &tiles, &[]);
        assert_eq!(plan.actions.len(), 1);
        // Simulate backend applying it, then re-reconcile.
        let applied = [obs(Toggle::Wifi, ObservedState::On).desired(true, TileSource::Manual, 0)];
        let plan2 = reconcile(cfg(), &applied, &[]);
        assert!(plan2.settled && plan2.actions.is_empty());
    }

    #[test]
    fn observation_flood_is_capped() {
        let many: Vec<_> = (0..500)
            .map(|_| obs(Toggle::Wifi, ObservedState::On))
            .collect();
        let plan = reconcile(cfg(), &many, &[]);
        assert_eq!(plan.dropped_observations, 500 - MAX_TILE_OBSERVATIONS);
        assert_eq!(plan.tiles.len(), 1);
    }

    #[test]
    fn empty_input_is_settled_and_honest() {
        let plan = reconcile(cfg(), &[], &[]);
        assert!(plan.settled);
        assert!(plan.tiles.is_empty());
        assert_eq!(
            can_turn_on(&plan, Toggle::Wifi),
            (false, Some("tile-not-present"))
        );
    }

    #[test]
    fn duplicate_slider_observations_plan_one_action() {
        let s = SliderObservation {
            slider: Slider::Volume,
            desired_percent: Some(80),
            observed_percent: Some(10),
            observed_age_secs: 0,
        };
        let plan = reconcile(cfg(), &[], &[s.clone(), s]);
        assert_eq!(plan.actions.len(), 1);
        assert_eq!(plan.dropped_observations, 1);
    }

    #[test]
    fn airplane_turning_off_unblocks_radios_in_same_plan() {
        let tiles = [
            obs(Toggle::Airplane, ObservedState::On).desired(false, TileSource::Manual, 0),
            obs(Toggle::Wifi, ObservedState::Off).desired(true, TileSource::Manual, 0),
        ];
        let plan = reconcile(cfg(), &tiles, &[]);
        assert_eq!(tile(&plan, Toggle::Wifi).display, DisplayState::Off);
        // Airplane action ordered before the radio action.
        assert_eq!(
            plan.actions,
            vec![
                ReconcileAction::SetToggle {
                    toggle: Toggle::Airplane,
                    on: false
                },
                ReconcileAction::SetToggle {
                    toggle: Toggle::Wifi,
                    on: true
                },
            ]
        );
    }

    #[test]
    fn bridges_desired_only_reprobes_and_projection_repairs() {
        let mut state = QuickState::default();
        state.wifi = true;
        let tiles = desired_observations(&state, TileSource::RestoredPreference, 0);
        assert_eq!(tiles.len(), Toggle::ALL.len());
        let plan = reconcile(cfg(), &tiles, &desired_slider_observations(&state));
        // No probe data: everything re-probes, nothing toggles blind.
        assert!(plan.actions.iter().all(|a| matches!(
            a,
            ReconcileAction::Reprobe { .. } | ReconcileAction::ReprobeSlider { .. }
        )));
        assert!(!plan.settled);

        // Projection applies set actions and repairs invariants.
        let tiles = [
            obs(Toggle::Airplane, ObservedState::Off).desired(true, TileSource::Manual, 0),
            obs(Toggle::Wifi, ObservedState::On),
        ];
        let plan = reconcile(cfg(), &tiles, &[]);
        let projected = project_state(&state, &plan);
        assert!(projected.airplane);
        assert!(!projected.wifi, "airplane invariant repaired");
        assert_eq!(projected.saved_radios(), Some((true, false)));
    }

    #[test]
    fn config_normalization_clamps_hostile_values() {
        let c = ReconcileConfig {
            stale_after_secs: u64::MAX,
            manual_override_secs: u64::MAX,
            slider_tolerance: 255,
        }
        .normalized();
        assert_eq!(c.stale_after_secs, 24 * 60 * 60);
        assert_eq!(c.slider_tolerance, 25);
    }
}
