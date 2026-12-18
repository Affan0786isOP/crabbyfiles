//! Clipboard Leap-1 bus wiring: pin / clear_sensitive / stats /
//! health descriptors and calls, plus the undo-capture gate
//! (effective sensitivity, never the stored flag alone).
//! Synthetic entries only.

use crabby_agent::apps::ClipboardApp;
use crabby_agent::bus::{BusError, SemanticApp};
use crabby_agent::Json;
use crabby_clipboard::{History, Source};

fn secret() -> String {
    ["ghp", "_1234567890abcdef"].concat()
}

/// History with one ordinary entry and one secret-looking entry
/// whose stored sensitive flag has been cleared (hand-edited
/// store simulation).
fn tampered_history() -> (History, u64, u64) {
    let mut history = History::new(50);
    history.add("ordinary note", Source::Manual, 100);
    history.add(&secret(), Source::Captured, 101);
    let ordinary_id = history
        .entries
        .iter()
        .find(|e| !e.is_sensitive())
        .unwrap()
        .id;
    let secret_entry = history
        .entries
        .iter_mut()
        .find(|e| e.is_sensitive())
        .unwrap();
    secret_entry.sensitive = false; // tamper: flag cleared, text still secret-looking
    let secret_id = secret_entry.id;
    assert!(history.get(secret_id).unwrap().is_sensitive());
    (history, ordinary_id, secret_id)
}

#[test]
fn descriptors_classify_new_verbs() {
    let app = ClipboardApp::new(History::new(50), false);
    let descs = app.descriptors();
    let find = |name: &str| descs.iter().find(|d| d.name == name).unwrap();
    assert!(find("pin").mutates && !find("pin").requires_confirmation);
    assert!(find("clear_sensitive").mutates && find("clear_sensitive").requires_confirmation);
    // stats carries the sensitive count and full totals:
    // sensitive-class.
    assert!(find("stats").sensitive && !find("stats").mutates);
    // health: plain read, safe only because its totals
    // exclude sensitive entries entirely (asserted below).
    assert!(!find("health").sensitive && !find("health").mutates);
}

#[test]
fn pin_round_trip_and_undo() {
    let (history, ordinary_id, _) = tampered_history();
    let mut app = ClipboardApp::new(history, false);
    let out = app
        .call(
            "pin",
            &Json::obj(vec![
                ("id", Json::Num(ordinary_id as f64)),
                ("pinned", Json::Bool(true)),
            ]),
            false,
            200,
        )
        .unwrap();
    assert_eq!(out.result.get("pinned").and_then(Json::as_bool), Some(true));
    let token = out.undo.expect("pin is undoable");
    let undone = app.undo(&token, 201).unwrap();
    assert_eq!(undone.get("pinned").and_then(Json::as_bool), Some(false));
    // Missing pinned flag is refused, not defaulted.
    assert!(app
        .call(
            "pin",
            &Json::obj(vec![("id", Json::Num(ordinary_id as f64))]),
            false,
            202
        )
        .is_err());
}

#[test]
fn pin_malformed_pinned_is_invalid_input_not_unpin() {
    let (mut history, ordinary_id, _) = tampered_history();
    history.set_pin(ordinary_id, true);
    let mut app = ClipboardApp::new(history, false);
    // Every non-boolean shape (and a missing flag) must be
    // InvalidInput and must leave the entry pinned; the old
    // opt_bool default silently unpinned it.
    let malformed = [
        Json::s("true"),
        Json::Num(1.0),
        Json::Num(0.0),
        Json::Null,
        Json::Arr(vec![Json::Bool(true)]),
    ];
    for (i, pinned) in malformed.into_iter().enumerate() {
        let err = app
            .call(
                "pin",
                &Json::obj(vec![
                    ("id", Json::Num(ordinary_id as f64)),
                    ("pinned", pinned),
                ]),
                false,
                200 + i as i64,
            )
            .err()
            .expect("call must fail");
        assert!(
            matches!(err, BusError::InvalidInput { .. }),
            "case {i}: {err:?}"
        );
    }
    let err = app
        .call(
            "pin",
            &Json::obj(vec![("id", Json::Num(ordinary_id as f64))]),
            false,
            210,
        )
        .err()
        .expect("call must fail");
    assert!(matches!(err, BusError::InvalidInput { .. }), "{err:?}");
    // Still pinned: prove it via a well-formed unpin + undo.
    let out = app
        .call(
            "pin",
            &Json::obj(vec![
                ("id", Json::Num(ordinary_id as f64)),
                ("pinned", Json::Bool(false)),
            ]),
            false,
            211,
        )
        .unwrap();
    assert_eq!(
        out.result.get("pinned").and_then(Json::as_bool),
        Some(false)
    );
    let token = out.undo.expect("ordinary unpin is undoable");
    assert!(
        token.description.contains("Re-pin"),
        "{}",
        token.description
    );
}

#[test]
fn pin_refuses_sensitive_and_sensitive_unpin_has_no_undo() {
    // Secret's flag is cleared in tampered_history: refusal
    // must use effective sensitivity, not the stored flag.
    let (history, _, secret_id) = tampered_history();
    let mut app = ClipboardApp::new(history, false);
    let err = app
        .call(
            "pin",
            &Json::obj(vec![
                ("id", Json::Num(secret_id as f64)),
                ("pinned", Json::Bool(true)),
            ]),
            false,
            200,
        )
        .err()
        .expect("call must fail");
    assert!(matches!(err, BusError::PermissionDenied { .. }), "{err:?}");
    assert!(!format!("{err:?}").contains("ghp_"));

    // Pinned outside the facade: unpin works, but no undo
    // token is offered (re-pinning would be refused).
    let (mut history, _, secret_id) = tampered_history();
    history.set_pin(secret_id, true);
    let mut app = ClipboardApp::new(history, false);
    let out = app
        .call(
            "pin",
            &Json::obj(vec![
                ("id", Json::Num(secret_id as f64)),
                ("pinned", Json::Bool(false)),
            ]),
            false,
            201,
        )
        .unwrap();
    assert_eq!(
        out.result.get("pinned").and_then(Json::as_bool),
        Some(false)
    );
    assert!(out.undo.is_none(), "sensitive unpin must not offer undo");
    assert!(out.note.unwrap().contains("cannot re-pin"));
}

#[test]
fn clear_sensitive_needs_confirmation_and_retains_nothing() {
    let (history, _, _) = tampered_history();
    let mut app = ClipboardApp::new(history, false);
    assert!(app
        .call("clear_sensitive", &Json::obj(vec![]), false, 200)
        .is_err());
    let out = app
        .call("clear_sensitive", &Json::obj(vec![]), true, 201)
        .unwrap();
    assert_eq!(out.result.get("removed").and_then(Json::as_u64), Some(1));
    assert!(
        out.undo.is_none(),
        "sensitive removal must not retain undo data"
    );
    let stats = app.call("stats", &Json::obj(vec![]), false, 202).unwrap();
    assert_eq!(
        stats.result.get("sensitive").and_then(Json::as_u64),
        Some(0)
    );
    assert_eq!(stats.result.get("total").and_then(Json::as_u64), Some(1));
}

#[test]
fn health_has_no_sensitive_count_or_content() {
    let (history, _, _) = tampered_history();
    let mut app = ClipboardApp::new(history, false);
    let out = app.call("health", &Json::obj(vec![]), false, 200).unwrap();
    // Totals exclude the sensitive entry entirely (1 ordinary
    // entry, not 2), so a readonly caller cannot infer the
    // sensitive count or size from health.
    assert_eq!(out.result.get("total").and_then(Json::as_u64), Some(1));
    assert_eq!(
        out.result.get("total_bytes").and_then(Json::as_u64),
        Some("ordinary note".len() as u64)
    );
    assert_eq!(
        out.result.get("unpinned_bytes").and_then(Json::as_u64),
        Some("ordinary note".len() as u64)
    );
    assert!(out.result.get("sensitive").is_none());
    assert_eq!(
        out.result
            .get("sensitive_masked_in_list")
            .and_then(Json::as_bool),
        Some(true)
    );
    assert!(!format!("{:?}", out.result).contains("ghp_"));
}

#[test]
fn undo_capture_uses_effective_sensitivity_not_flag() {
    // Delete: cleared-flag secret must not be retained.
    let (history, _, secret_id) = tampered_history();
    let mut app = ClipboardApp::new(history, false);
    let out = app
        .call(
            "delete",
            &Json::obj(vec![("id", Json::Num(secret_id as f64))]),
            true,
            200,
        )
        .unwrap();
    assert!(
        out.undo.is_none(),
        "secret retained in undo token: {:?}",
        out.undo
    );
    assert!(out.note.unwrap().contains("not retained"));

    // Clear-unpinned: ordinary entry captured, secret not.
    let (history, _, _) = tampered_history();
    let mut app = ClipboardApp::new(history, false);
    let out = app
        .call("clear_unpinned", &Json::obj(vec![]), true, 200)
        .unwrap();
    let token = out.undo.expect("ordinary entry is undoable");
    let payload = format!("{:?}", token.payload);
    assert!(payload.contains("ordinary note"), "{payload}");
    assert!(
        !payload.contains("ghp_"),
        "secret in undo payload: {payload}"
    );
    assert!(out.note.unwrap().contains("not retained"));
}
