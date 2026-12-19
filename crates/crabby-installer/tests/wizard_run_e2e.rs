//! Wizard-to-helper bridge end-to-end: drive `WizardRun`
//! through the real `crabby-installer-helper` binary (no
//! pkexec in the test environment; peer policy still
//! applies). The demo state's target is unprobed demo data,
//! so the honest outcome is a refused verdict rendered by
//! the bridge with explanations — what is proven is the
//! whole surface: seal, confirm binding, dispatch, event
//! mapping, terminal phase. Nothing touches a disk.

#![cfg(unix)]

use crabby_installer::helper::Secret;
use crabby_installer::model::InstallerState;
use crabby_installer::wizard_run::{PkexecTransport, RunPhase, WizardRun};
use std::path::PathBuf;
use std::time::Duration;

fn confirmed_run() -> WizardRun {
    confirmed_run_encrypt(false)
}

fn confirmed_run_encrypt(encrypt: bool) -> WizardRun {
    let mut state = InstallerState::demo();
    state.erase_acknowledged = true;
    state.encrypt_root = encrypt;
    let mut run = WizardRun::prepare(&state).unwrap();
    let device = run.manifest().disk_device.clone();
    let digest = run.manifest().digest_hex.clone();
    run.confirm(&device, &digest).unwrap();
    run
}

fn transport() -> PkexecTransport {
    let mut t = PkexecTransport::new(PathBuf::from(env!("CARGO_BIN_EXE_crabby-installer-helper")));
    t.use_pkexec = false;
    t.timeout = Duration::from_secs(30);
    t
}

#[test]
fn wizard_validate_against_real_helper_refuses_honestly() {
    let mut run = confirmed_run();
    run.run_validate(&mut transport()).unwrap();
    assert_eq!(run.phase(), &RunPhase::Refused);
    assert!(!run.refusals().is_empty(), "{:?}", run.summary_lines());
    assert!(
        run.log().iter().any(|l| l.contains("received")),
        "{:?}",
        run.log()
    );
    // Terminal: the bridge will not re-dispatch a refused run.
    assert!(run.run_validate(&mut transport()).is_err());
}

#[test]
fn wizard_execute_against_real_helper_never_simulates_success() {
    let mut run = confirmed_run();
    // Plain plan, no LUKS secret: the user password captured
    // at prepare is transported, so no missing-secret code.
    run.run_execute(&mut transport(), None).unwrap();
    assert_eq!(run.phase(), &RunPhase::Refused);
    assert!(
        !run.refusals()
            .iter()
            .any(|r| r.code == "user-password-missing" || r.code == "luks-passphrase-missing"),
        "{:?}",
        run.summary_lines()
    );
    assert!(
        run.progress().fraction() < 1.0,
        "refused execute must not render a full progress bar"
    );
    assert!(run
        .summary_lines()
        .iter()
        .any(|l| l.starts_with("refused [")));
}

#[test]
fn wizard_encrypting_validate_and_execute_two_secret() {
    // Validate reports both required kinds in the log.
    let mut run = confirmed_run_encrypt(true);
    run.run_validate(&mut transport()).unwrap();
    assert_eq!(run.phase(), &RunPhase::Refused);
    assert!(
        run.log()
            .iter()
            .any(|l| l.contains("user-password will be required")),
        "{:?}",
        run.log()
    );
    assert!(
        run.log()
            .iter()
            .any(|l| l.contains("luks-passphrase will be required")),
        "{:?}",
        run.log()
    );
    // Execute with the LUKS passphrase: captured user
    // password plus LUKS both delivered, so neither missing
    // code; still refused honestly (unprobed target/gates).
    let mut run = confirmed_run_encrypt(true);
    let luks = Secret::from_bytes(b"correct horse battery".to_vec()).unwrap();
    run.run_execute(&mut transport(), Some(luks)).unwrap();
    assert_eq!(run.phase(), &RunPhase::Refused);
    assert!(
        !run.refusals()
            .iter()
            .any(|r| r.code == "user-password-missing" || r.code == "luks-passphrase-missing"),
        "{:?}",
        run.summary_lines()
    );
    assert!(!format!("{:?}", run.log()).contains("correct horse"));
    // Execute encrypting without the LUKS passphrase refuses
    // in preflight, before dispatch.
    let mut run = confirmed_run_encrypt(true);
    let err = run.run_execute(&mut transport(), None).unwrap_err();
    assert!(err.contains("preflight refused"), "{err}");
    assert!(
        run.refusals()
            .iter()
            .any(|r| r.code == "luks-passphrase-missing"),
        "{:?}",
        run.summary_lines()
    );
}
