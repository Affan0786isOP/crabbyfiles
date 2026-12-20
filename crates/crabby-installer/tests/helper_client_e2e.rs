//! GUI-side helper client end-to-end: invoke the real
//! `crabby-installer-helper` binary through `helper_client`
//! (no pkexec in the test environment; peer policy still
//! applies and the test process is the authorised uid by
//! default). The demo manifest's target does not exist on the
//! test host, so a refused verdict with target codes is the
//! expected, honest outcome — what is proven is the whole
//! invocation surface: preflight, private socket dir, request
//! envelope, two-secret pipes (user password fd 3, LUKS
//! passphrase fd 4), strict event parse, verdict, cleanup.
//! Nothing touches a disk.

#![cfg(unix)]

use crabby_installer::helper::{HelperRequest, Secret};
use crabby_installer::helper_client::{invoke, HelperInvocation, HelperMode};
use crabby_installer::manifest::build_manifest;
use crabby_installer::model::InstallerState;
use std::path::PathBuf;
use std::time::Duration;

fn request(encrypt: bool) -> HelperRequest {
    let mut state = InstallerState::demo();
    state.erase_acknowledged = true;
    state.encrypt_root = encrypt;
    let m = build_manifest(&state).unwrap();
    HelperRequest {
        typed_device: m.disk_device.clone(),
        approved_digest: m.digest_hex.clone(),
        manifest_text: m.render_text(),
    }
}

fn invocation(mode: HelperMode, dir: &PathBuf) -> HelperInvocation {
    let mut inv = HelperInvocation::new(
        mode,
        PathBuf::from(env!("CARGO_BIN_EXE_crabby-installer-helper")),
    );
    inv.use_pkexec = false;
    inv.socket_parent = Some(dir.clone());
    inv.timeout = Duration::from_secs(30);
    inv
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("crabby-client-e2e-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn validate_round_trip_refuses_unknown_target_and_cleans_up() {
    let dir = temp_dir("validate");
    let outcome = invoke(&request(false), invocation(HelperMode::Validate, &dir)).unwrap();
    assert!(outcome.refused(), "{outcome:?}");
    assert!(
        outcome.events.iter().any(|e| e.kind == "request_received"),
        "{outcome:?}"
    );
    assert!(!outcome.refusal_codes.is_empty(), "{outcome:?}");
    // Validate takes no secrets and reports what execute
    // will require: user password always, LUKS only when
    // encrypting (this plan is plain).
    let required: Vec<Option<&str>> = outcome
        .events
        .iter()
        .filter(|e| e.kind == "secret_required")
        .map(|e| e.field("kind"))
        .collect();
    assert_eq!(required, vec![Some("user-password")], "{outcome:?}");
    // Private socket dir removed after the exchange.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn execute_with_two_secret_pipes_reaches_helper_without_leaking() {
    let dir = temp_dir("secret");
    let mut inv = invocation(HelperMode::Execute, &dir);
    inv.user_password = Some(Secret::from_bytes(b"user-password-value".to_vec()).unwrap());
    inv.secret = Some(Secret::from_bytes(b"correct horse battery".to_vec()).unwrap());
    let outcome = invoke(&request(true), inv).unwrap();
    // Target refusals expected; neither missing code may be
    // among them (both pipes delivered, user first), and
    // neither secret's bytes appear in the outcome.
    assert!(outcome.refused(), "{outcome:?}");
    for code in ["user-password-missing", "luks-passphrase-missing"] {
        assert!(
            !outcome.refusal_codes.iter().any(|c| c == code),
            "{code} in {outcome:?}"
        );
    }
    assert!(!format!("{outcome:?}").contains("correct horse"));
    assert!(!format!("{outcome:?}").contains("user-password-value"));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_encrypting_reports_both_secret_required_kinds() {
    let dir = temp_dir("validate-encrypt");
    let outcome = invoke(&request(true), invocation(HelperMode::Validate, &dir)).unwrap();
    let required: Vec<Option<&str>> = outcome
        .events
        .iter()
        .filter(|e| e.kind == "secret_required")
        .map(|e| e.field("kind"))
        .collect();
    assert_eq!(
        required,
        vec![Some("user-password"), Some("luks-passphrase")],
        "{outcome:?}"
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preflight_refusal_never_spawns() {
    let dir = temp_dir("preflight");
    // Encrypting execute with neither secret: both missing
    // codes, refused before launching anything (no socket
    // dir created).
    let err = invoke(&request(true), invocation(HelperMode::Execute, &dir)).unwrap_err();
    assert!(err.contains("user-password-missing"), "{err}");
    assert!(err.contains("luks-passphrase-missing"), "{err}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    // User password alone on an encrypting plan: only the
    // LUKS code remains.
    let mut inv = invocation(HelperMode::Execute, &dir);
    inv.user_password = Some(Secret::from_bytes(b"user-password-value".to_vec()).unwrap());
    let err = invoke(&request(true), inv).unwrap_err();
    assert!(err.contains("luks-passphrase-missing"), "{err}");
    assert!(!err.contains("user-password-missing"), "{err}");
    // LUKS alone: only the user-password code.
    let mut inv = invocation(HelperMode::Execute, &dir);
    inv.secret = Some(Secret::from_bytes(b"correct horse battery".to_vec()).unwrap());
    let err = invoke(&request(true), inv).unwrap_err();
    assert!(err.contains("user-password-missing"), "{err}");
    assert!(!err.contains("luks-passphrase-missing"), "{err}");
    // Plain execute with a LUKS passphrase: unexpected.
    let mut inv = invocation(HelperMode::Execute, &dir);
    inv.user_password = Some(Secret::from_bytes(b"user-password-value".to_vec()).unwrap());
    inv.secret = Some(Secret::from_bytes(b"correct horse battery".to_vec()).unwrap());
    let err = invoke(&request(false), inv).unwrap_err();
    assert!(err.contains("luks-passphrase-unexpected"), "{err}");
    // Validate with a user password: unexpected, never spawns.
    let mut inv = invocation(HelperMode::Validate, &dir);
    inv.user_password = Some(Secret::from_bytes(b"user-password-value".to_vec()).unwrap());
    let err = invoke(&request(false), inv).unwrap_err();
    assert!(err.contains("user-password-unexpected"), "{err}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
