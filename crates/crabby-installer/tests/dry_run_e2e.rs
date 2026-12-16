//! End-to-end dry-run harness: walks the whole installer +
//! first-boot flow the way a user would, asserting the safety
//! contract at every stage. Nothing here touches a disk; the
//! point is that the full pipeline (state -> validation ->
//! plan -> dry-run log -> progress -> config bundle -> OOBE
//! apply plan) is coherent, and that every `execute_real`
//! still refuses. Real execution stays gated on the helper,
//! QEMU install test, and real-hardware checks in
//! docs/DISTRO_INSTALLER.md.

use crabby_installer::firstboot::{should_run, FirstBootStep, ThemeChoice};
use crabby_installer::model::{PartitionMode, RootFs};
use crabby_installer::{
    build_config_bundle, FirstBootState, InstallerState, PersistencePlan, Progress, Step,
};

fn acknowledged(mode: PartitionMode) -> InstallerState {
    let mut state = InstallerState::demo();
    state.mode = mode;
    state.erase_acknowledged = true;
    if mode == PartitionMode::Manual {
        // Demo disk 0: p3 is the 111 GiB ext4 "data" partition,
        // p1 the existing EFI partition.
        state.manual_root = Some(2);
        state.manual_esp = Some(0);
    }
    state
}

#[test]
fn full_walkthrough_all_modes_plan_progress_and_refusal() {
    for mode in PartitionMode::ALL {
        let mut state = acknowledged(mode);
        // Walk every wizard step in order; each must validate
        // with the demo state (Summary included: ack is set).
        for step in Step::ALL {
            state.step = step;
            let errors = state.step_errors(step);
            assert!(errors.is_empty(), "{mode:?} {step:?}: {errors:?}");
        }
        // Advance/back through the wizard like a user.
        state.step = Step::Welcome;
        while state.step != Step::Finished {
            state.advance().expect("advance should succeed");
        }
        // Calamares rule: no going back once finished.
        assert!(!state.back());
        assert_eq!(state.step, Step::Finished);

        let plan = state.build_plan().expect("plan builds");
        assert!(!plan.jobs.is_empty());
        assert!(plan.total_weight() > 0);
        // Destructive work is flagged, never hidden.
        assert!(plan.jobs.iter().any(|j| j.destructive));
        let log = plan.dry_run_log();
        assert!(log[0].contains("DRY RUN"));
        assert!(log.last().unwrap().contains("nothing was changed"));
        assert_eq!(log.len(), plan.jobs.len() + 2);
        // JSON export is labelled prototype/dry-run and never
        // carries the user's password.
        let json = plan.to_json(&state);
        assert!(json.contains("\"prototype\": true"));
        assert!(json.contains("\"dry_run\": true"));
        assert!(!json.contains(&state.user.password));

        // Simulated progress reaches exactly done.
        let mut progress = Progress::new(plan.clone());
        assert_eq!(progress.fraction(), 0.0);
        progress.advance(plan.total_weight() as f32 / 2.0);
        assert!(!progress.is_done());
        progress.advance(plan.total_weight() as f32);
        assert!(progress.is_done());
        assert_eq!(progress.completed_jobs(), plan.jobs.len());

        // The safety contract: real execution always refuses,
        // in every mode, however valid the plan is.
        let err = plan.execute_real().unwrap_err();
        assert!(err.contains("refused"), "{mode:?}: {err}");
    }
}

#[test]
fn unacknowledged_erase_and_bad_user_block_the_plan() {
    let mut state = InstallerState::demo();
    state.erase_acknowledged = false;
    assert!(state.build_plan().is_err());

    let mut state = acknowledged(PartitionMode::EraseDisk);
    state.user.password_confirm = "different-password".into();
    assert!(state.build_plan().is_err());
}

#[test]
fn config_bundle_is_complete_and_password_free() {
    for root_fs in [RootFs::Ext4, RootFs::Btrfs] {
        let mut state = acknowledged(PartitionMode::EraseDisk);
        state.root_fs = root_fs;
        state.encrypt_root = true;
        state.separate_home = true;
        let bundle = build_config_bundle(&state).expect("bundle builds");
        let paths: Vec<&str> = bundle.files.iter().map(|f| f.path.as_str()).collect();
        for want in [
            "etc/locale.conf",
            "etc/timezone",
            "etc/fstab",
            "etc/default/grub",
            "boot/grub/grub.cfg",
        ] {
            assert!(
                paths.contains(&want),
                "{root_fs:?} missing {want}: {paths:?}"
            );
        }
        let manifest = bundle.render_manifest();
        assert!(manifest.starts_with("DRY RUN"));
        // Placeholder UUIDs are labelled, passwords never appear.
        assert!(manifest.contains("placeholder") || manifest.contains("UUID="));
        assert!(!manifest.contains(&state.user.password));
        for file in &bundle.files {
            assert!(!file.content.contains(&state.user.password));
        }
    }
}

#[test]
fn persistence_plan_validates_but_never_executes() {
    let mut plan = PersistencePlan::default();
    plan.confirmed_device = Some(plan.device.clone());
    let report = plan.validate(crabby_installer::persistence::TargetFacts {
        is_boot_medium: false,
        has_existing_data: false,
        available_gib: 32,
    });
    assert!(report.is_ok(), "{:?}", report.errors);
    assert!(plan.execute_real().is_err());
    // Unconfirmed device must not validate.
    let unconfirmed = PersistencePlan::default();
    assert!(!unconfirmed
        .validate(crabby_installer::persistence::TargetFacts {
            is_boot_medium: false,
            has_existing_data: false,
            available_gib: 32,
        })
        .is_ok());
}

#[test]
fn first_boot_walkthrough_and_once_only_gate() {
    // Once-per-home gate matrix: opt-out always wins.
    assert!(should_run(false, false, false));
    assert!(!should_run(true, false, false));
    assert!(should_run(true, false, true));
    assert!(!should_run(false, true, true));

    for theme in ThemeChoice::ALL {
        let mut fb = FirstBootState {
            theme,
            ..FirstBootState::default()
        };
        // Deny-by-default agent access; telemetry locked off.
        assert!(!fb.agent_access);
        let mut seen = vec![fb.step];
        while fb.advance() {
            seen.push(fb.step);
        }
        assert_eq!(seen, FirstBootStep::ALL);
        assert!(!fb.advance());
        while fb.back() {}
        assert_eq!(fb.step, FirstBootStep::Welcome);

        let toml = fb.settings_toml();
        assert!(toml.contains("telemetry = false"));
        assert!(toml.contains("agent_access = false"));
        assert!(toml.contains(theme.settings_value()));
        let plan = fb.apply_plan();
        assert!(plan.iter().any(|l| l.contains("telemetry off (locked)")));
        assert!(plan.iter().any(|l| l.contains("done marker")));
    }
}
