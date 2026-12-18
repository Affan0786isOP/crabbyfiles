//! GUI-side helper client end-to-end: invoke the real
//! `crabby-installer-helper` binary through `helper_client`
//! (no pkexec in the test environment; peer policy still
//! applies and the test process is the authorised uid by
//! default). The demo manifest's target does not exist on the
//! test host, so a refused verdict with target codes is the
//! expected, honest outcome — what is proven is the whole
//! invocation surface: preflight, private socket dir, request
//! envelope, secret pipe, strict event parse, verdict,
//! cleanup. Nothing touches a disk.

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
    // Private socket dir removed after the exchange.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn execute_with_secret_pipe_reaches_helper_without_leaking() {
    let dir = temp_dir("secret");
    let mut inv = invocation(HelperMode::Execute, &dir);
    inv.secret = Some(Secret::from_bytes(b"correct horse battery".to_vec()).unwrap());
    let outcome = invoke(&request(true), inv).unwrap();
    // Target refusals expected; secret-missing must NOT be
    // among them (the pipe delivered), and the secret bytes
    // appear nowhere in the outcome.
    assert!(outcome.refused(), "{outcome:?}");
    assert!(
        !outcome.refusal_codes.iter().any(|c| c == "secret-missing"),
        "{outcome:?}"
    );
    assert!(!format!("{outcome:?}").contains("correct horse"));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preflight_refusal_never_spawns() {
    let dir = temp_dir("preflight");
    // Encrypting execute without a secret: client refuses
    // before launching anything (no socket dir created).
    let err = invoke(&request(true), invocation(HelperMode::Execute, &dir)).unwrap_err();
    assert!(err.contains("secret-missing"), "{err}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
