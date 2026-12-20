//! Hyprland window control (Leap 8): apply host focus/close
//! requests to guest windows through `hyprctl`, the Hyprland
//! sibling of [`crate::x11_window_control`] and
//! [`crate::wayland_window_control`].
//!
//! Unlike the X11 and Wayland backends this one spawns an
//! external tool: Hyprland's IPC is what `hyprctl` speaks,
//! and reimplementing it here would duplicate a moving
//! target for no honesty gain. The spawn surface is kept as
//! small as possible: argv only, never a shell, stdin and
//! stderr discarded, stdout read under the enumerator byte
//! cap ([`MAX_ENUMERATOR_BYTES`]), each invocation timed
//! out and killed rather than left to hang the apply. The
//! environment is inherited, because `hyprctl` finds its
//! compositor through `$HYPRLAND_INSTANCE_SIGNATURE` /
//! `$XDG_RUNTIME_DIR` exactly as the operator's own
//! `hyprctl` would.
//!
//! Why requests match by title, not by id: the windows feed
//! ([`crate::window_feed`]) folds Hyprland's 64-bit client
//! addresses into the protocol `u32` id (`hi ^ lo`), so the
//! id the host holds cannot be dispatched on — the fold is
//! lossy and `hyprctl dispatch` wants the real address.
//! Instead the caller passes the exact title the feed
//! reported for that id, this module re-enumerates clients
//! with `hyprctl clients -j`, and it dispatches
//! `focuswindow address:0x…` / `closewindow address:0x…`
//! only when exactly one live client's sanitized title
//! equals the requested title byte for byte — the same
//! title-matching rule as the Wayland backend.
//!
//! Honesty rules:
//! - Candidates are exactly the clients the feed announces:
//!   `mapped == false` and `hidden == true` clients never
//!   match, the title falls back `title` → `initialTitle` →
//!   `class` and is sanitized with the feed's own sanitizer,
//!   and untitled clients never match. A candidate whose
//!   address is missing, not nonzero hex, or folds to
//!   window id 0 is an error, mirroring the feed parser,
//!   never a guessed address.
//! - A title matching zero candidates (window gone,
//!   retitled, hidden, or unmapped since the feed announced
//!   it) or more than one (two windows share the title, so
//!   picking either could focus or close the wrong one) is
//!   refused and counted in `refused_unknown`; nothing is
//!   dispatched for it, never a guess.
//! - `hyprctl clients -j` failing (nonzero exit, spawn
//!   failure, timeout, over-cap or non-JSON output) is an
//!   error naming `hyprctl` before anything is dispatched.
//!   Error messages never echo client titles or `hyprctl`
//!   output.
//! - Dispatching is best-effort: Hyprland may ignore a
//!   dispatch (focus policy, a window that vanished
//!   mid-apply). `applied` counts dispatches that exited
//!   zero, not windows proven focused or closed; the host
//!   confirms outcomes via the window announcements it
//!   already receives. Duplicate requests in one batch are
//!   applied as asked (the CLI/sync layer dedupes upstream).
//! - A dispatch that fails (nonzero exit, spawn failure,
//!   timeout, over-cap output) stops the batch and returns
//!   an error naming the dispatch failure and how many
//!   earlier requests were already applied, because those
//!   dispatches really happened and the caller must not
//!   treat the batch as unapplied. No report is returned in
//!   that case; the sync loop counts it as a failed apply
//!   and the host confirms actual outcomes via
//!   announcements.
//! - The request batch itself is capped at
//!   [`MAX_WINDOW_CONTROL_REQUESTS`], and a bad batch (zero
//!   id, empty or control-bearing title, over the cap) is
//!   refused before spawning anything. An empty batch is a
//!   no-op success and spawns nothing.
//! - Evidence so far is fixture-only: the tests drive a
//!   fake `hyprctl` through the runner seam. No real
//!   Hyprland compositor has confirmed focus/close through
//!   this path yet, and none is claimed.

use crate::window_feed::{parse_hex_u64, parse_json, sanitize_title, Json, MAX_ENUMERATOR_BYTES};
use crate::x11_window_control::{
    WindowControlAction, WindowControlReport, MAX_WINDOW_CONTROL_REQUESTS,
};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Per-invocation ceiling for one `hyprctl` run. Local IPC
/// answers in milliseconds; anything near this is a wedged
/// compositor or a wrong binary, and the apply must refuse
/// rather than hang.
const HYPRCTL_TIMEOUT: Duration = Duration::from_secs(10);

/// One window-control request: ask Hyprland to focus or
/// close the window the feed announced as `id` with exactly
/// this `title`. The `id` is the feed's folded-address id,
/// carried for correlation and validation only — matching
/// is by exact unique title and dispatching is by the real
/// client address, as the module docs explain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HyprlandWindowControlRequest {
    pub action: WindowControlAction,
    pub id: u32,
    pub title: String,
}

/// Fail fast on a batch that can never be dispatched as
/// asked — over the request ceiling, a zero window id, or a
/// title that cannot be a feed title (empty/whitespace-only,
/// or carrying control characters the feed sanitizer would
/// have removed) — before spawning, so a bad batch never
/// touches the compositor.
fn validate_requests(requests: &[HyprlandWindowControlRequest]) -> Result<(), String> {
    if requests.len() > MAX_WINDOW_CONTROL_REQUESTS {
        return Err(format!(
            "{} window-control requests, over the {MAX_WINDOW_CONTROL_REQUESTS} cap",
            requests.len()
        ));
    }
    for request in requests {
        if request.id == 0 {
            return Err(format!(
                "window-control {} request for window id 0",
                request.action.label()
            ));
        }
        if request.title.trim().is_empty() {
            return Err(format!(
                "window-control {} request for window id {} has an empty title; \
                 Hyprland control matches by exact title",
                request.action.label(),
                request.id
            ));
        }
        if request.title.chars().any(char::is_control) {
            return Err(format!(
                "window-control {} request for window id {} has a title with \
                 control characters; feed titles are sanitized, so it can \
                 never match",
                request.action.label(),
                request.id
            ));
        }
    }
    Ok(())
}

/// One finished `hyprctl` invocation as the apply logic
/// sees it. `stdout` is already bounded by the runner to
/// the enumerator cap plus one byte, so an over-cap output
/// is observable (and refused) without ever being held
/// whole. `status` is the exit status rendered for error
/// messages; it never carries output text.
#[derive(Clone, Debug)]
struct HyprctlOutput {
    success: bool,
    status: String,
    stdout: Vec<u8>,
}

/// Apply focus/close `requests` through the `hyprctl`
/// binary at `hyprctl_bin` (`None` = `hyprctl` on `$PATH`).
/// An empty batch is a no-op success and spawns nothing.
pub fn apply_hyprland_window_control(
    hyprctl_bin: Option<&Path>,
    requests: &[HyprlandWindowControlRequest],
) -> Result<WindowControlReport, String> {
    let bin = hyprctl_bin.unwrap_or_else(|| Path::new("hyprctl"));
    apply_with_runner(requests, &mut |args| run_hyprctl(bin, args))
}

/// The apply logic over an injectable runner, so tests can
/// drive fake `hyprctl` responses and record dispatch argv
/// without spawning. The runner receives argv without the
/// program name (`["clients", "-j"]`,
/// `["dispatch", "focuswindow", "address:0x…"]`) and must
/// return stdout bounded as [`HyprctlOutput`] describes;
/// a runner error (spawn failure, timeout) is propagated
/// as the apply error.
fn apply_with_runner(
    requests: &[HyprlandWindowControlRequest],
    runner: &mut dyn FnMut(&[&str]) -> Result<HyprctlOutput, String>,
) -> Result<WindowControlReport, String> {
    validate_requests(requests)?;
    if requests.is_empty() {
        return Ok(WindowControlReport::default());
    }
    let clients = runner(&["clients", "-j"])?;
    if !clients.success {
        return Err(format!("hyprctl clients -j failed ({})", clients.status));
    }
    let candidates = parse_candidates(&clients.stdout)?;

    let mut report = WindowControlReport::default();
    for request in requests {
        // Exactly one candidate whose sanitized title is
        // the requested title, or the request is refused
        // undispatched: zero matches means the window is
        // gone or retitled, several means acting could hit
        // the wrong window.
        let mut matched: Option<u64> = None;
        let mut ambiguous = false;
        for (address, title) in &candidates {
            if *title == request.title {
                if matched.is_some() {
                    ambiguous = true;
                    break;
                }
                matched = Some(*address);
            }
        }
        let Some(address) = matched.filter(|_| !ambiguous) else {
            report.refused_unknown += 1;
            continue;
        };
        let verb = match request.action {
            WindowControlAction::Focus => "focuswindow",
            WindowControlAction::Close => "closewindow",
        };
        let selector = format!("address:0x{address:x}");
        let dispatched = runner(&["dispatch", verb, &selector]).map_err(|e| {
            format!(
                "{e} (after {} applied request(s) in this batch)",
                report.applied
            )
        })?;
        if dispatched.stdout.len() > MAX_ENUMERATOR_BYTES {
            return Err(format!(
                "hyprctl dispatch {verb} output is over the {MAX_ENUMERATOR_BYTES}-byte cap \
                 (after {} applied request(s) in this batch)",
                report.applied
            ));
        }
        if !dispatched.success {
            return Err(format!(
                "hyprctl dispatch {verb} failed ({}) \
                 (after {} applied request(s) in this batch)",
                dispatched.status, report.applied
            ));
        }
        report.applied += 1;
    }
    Ok(report)
}

/// Parse `hyprctl clients -j` output into dispatchable
/// candidates `(address, sanitized title)`, applying the
/// feed parser's rules exactly: hidden/unmapped clients
/// skipped before validation, address must be nonzero hex
/// folding to a nonzero id, title falls back
/// `title` → `initialTitle` → `class`, untitled clients
/// skipped. Errors name the gap, never a title or raw
/// output.
fn parse_candidates(stdout: &[u8]) -> Result<Vec<(u64, String)>, String> {
    if stdout.len() > MAX_ENUMERATOR_BYTES {
        return Err(format!(
            "hyprctl clients -j output is {} bytes, over the {MAX_ENUMERATOR_BYTES}-byte cap",
            stdout.len()
        ));
    }
    let text = std::str::from_utf8(stdout)
        .map_err(|_| "hyprctl clients -j output is not valid UTF-8".to_string())?;
    // Parser detail is dropped on purpose: it can quote
    // object keys from the output, and error messages here
    // never echo compositor text.
    let root =
        parse_json(text).map_err(|_| "hyprctl clients -j output is not valid JSON".to_string())?;
    let Json::Array(clients) = &root else {
        return Err("hyprctl clients -j output is not a JSON array".into());
    };
    let mut candidates = Vec::new();
    for client in clients {
        if client.get("mapped").and_then(Json::as_bool) == Some(false)
            || client.get("hidden").and_then(Json::as_bool) == Some(true)
        {
            continue;
        }
        let address = client
            .get("address")
            .and_then(Json::as_str)
            .ok_or("hyprland client without an address")?;
        let addr =
            parse_hex_u64(address).ok_or("hyprland client address is not a nonzero hex address")?;
        if ((addr >> 32) as u32) ^ (addr as u32) == 0 {
            return Err("hyprland client address folds to window id 0".into());
        }
        let raw_title = ["title", "initialTitle", "class"]
            .iter()
            .find_map(|key| {
                client
                    .get(key)
                    .and_then(Json::as_str)
                    .filter(|t| !t.trim().is_empty())
            })
            .unwrap_or("");
        // Untitled clients cannot be the announced window
        // (the feed skips them too); skipping is honest,
        // inventing a title is not.
        if let Some(title) = sanitize_title(raw_title) {
            candidates.push((addr, title));
        }
    }
    Ok(candidates)
}

/// Run one `hyprctl` invocation: argv only, no shell, stdin
/// and stderr discarded (stderr text is never echoed, so a
/// title in it cannot leak), stdout drained under the
/// enumerator cap, killed at [`HYPRCTL_TIMEOUT`].
fn run_hyprctl(bin: &Path, args: &[&str]) -> Result<HyprctlOutput, String> {
    if bin.as_os_str().is_empty() {
        return Err("hyprctl binary path is empty".into());
    }
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run hyprctl ({}): {e}", bin.display()))?;
    // Drain stdout on a thread so a chatty or wedged child
    // cannot deadlock against a full pipe while we poll for
    // exit. Only cap+1 bytes are kept; the rest is drained
    // and discarded so the child can finish and the caller
    // can refuse the over-cap output.
    let (tx, rx) = std::sync::mpsc::channel::<std::io::Result<Vec<u8>>>();
    if let Some(mut pipe) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut kept: Vec<u8> = Vec::new();
            let mut chunk = [0u8; 8192];
            let result = loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break Ok(kept),
                    Ok(n) => {
                        let room = (MAX_ENUMERATOR_BYTES + 1).saturating_sub(kept.len());
                        kept.extend_from_slice(&chunk[..n.min(room)]);
                    }
                    Err(e) => break Err(e),
                }
            };
            let _ = tx.send(result);
        });
    }
    let deadline = Instant::now() + HYPRCTL_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "hyprctl {} timed out after {}s",
                        args.first().copied().unwrap_or(""),
                        HYPRCTL_TIMEOUT.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("waiting on hyprctl failed: {e}"));
            }
        }
    };
    // The child exited, so its stdout pipe is at EOF unless
    // a grandchild inherited it; bound the wait for the
    // reader either way.
    let stdout = match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(e)) => return Err(format!("reading hyprctl output failed: {e}")),
        Err(_) => return Err("hyprctl output pipe did not close".into()),
    };
    Ok(HyprctlOutput {
        success: status.success(),
        status: status.to_string(),
        stdout,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fake `hyprctl` behind the runner seam: serves a fixed
    /// `clients -j` response, records every argv, and can be
    /// told to fail the Nth dispatch (1-based).
    struct FakeHyprctl {
        clients_stdout: Vec<u8>,
        clients_success: bool,
        dispatch_fail_at: Option<usize>,
        dispatches: usize,
        calls: Vec<Vec<String>>,
    }

    impl FakeHyprctl {
        fn with_clients(clients_json: &str) -> Self {
            Self {
                clients_stdout: clients_json.as_bytes().to_vec(),
                clients_success: true,
                dispatch_fail_at: None,
                dispatches: 0,
                calls: Vec::new(),
            }
        }

        fn run(&mut self, args: &[&str]) -> Result<HyprctlOutput, String> {
            self.calls
                .push(args.iter().map(|a| a.to_string()).collect());
            if args == ["clients", "-j"] {
                return Ok(HyprctlOutput {
                    success: self.clients_success,
                    status: if self.clients_success {
                        "exit status: 0".into()
                    } else {
                        "exit status: 1".into()
                    },
                    stdout: self.clients_stdout.clone(),
                });
            }
            assert_eq!(args.first(), Some(&"dispatch"), "unexpected argv {args:?}");
            self.dispatches += 1;
            let fail = self.dispatch_fail_at == Some(self.dispatches);
            Ok(HyprctlOutput {
                success: !fail,
                status: if fail {
                    "exit status: 1".into()
                } else {
                    "exit status: 0".into()
                },
                stdout: b"ok\n".to_vec(),
            })
        }

        fn dispatch_calls(&self) -> Vec<Vec<String>> {
            self.calls
                .iter()
                .filter(|c| c.first().map(String::as_str) == Some("dispatch"))
                .cloned()
                .collect()
        }
    }

    fn request(action: WindowControlAction, id: u32, title: &str) -> HyprlandWindowControlRequest {
        HyprlandWindowControlRequest {
            action,
            id,
            title: title.to_string(),
        }
    }

    fn apply(
        fake: &mut FakeHyprctl,
        requests: &[HyprlandWindowControlRequest],
    ) -> Result<WindowControlReport, String> {
        apply_with_runner(requests, &mut |args| fake.run(args))
    }

    #[test]
    fn unique_title_match_dispatches_exact_argv() {
        let mut fake = FakeHyprctl::with_clients(
            r#"[
                {"address":"0x55a1b2c3d4e0","mapped":true,"hidden":false,
                 "title":"Editor — notes.txt","initialTitle":"Editor","class":"code"},
                {"address":"0x55a1b2c3d500","mapped":true,"hidden":false,
                 "title":"Terminal","initialTitle":"Terminal","class":"kitty"}
            ]"#,
        );
        // Feed ids are folded addresses and deliberately do
        // not equal the client addresses: matching is by
        // exact title, dispatching by real address.
        let report = apply(
            &mut fake,
            &[
                request(WindowControlAction::Focus, 4242, "Editor — notes.txt"),
                request(WindowControlAction::Close, 4243, "Terminal"),
            ],
        )
        .unwrap();
        assert_eq!(
            report,
            WindowControlReport {
                applied: 2,
                refused_unknown: 0
            }
        );
        assert_eq!(
            fake.calls,
            vec![
                vec!["clients".to_string(), "-j".to_string()],
                vec![
                    "dispatch".to_string(),
                    "focuswindow".to_string(),
                    "address:0x55a1b2c3d4e0".to_string(),
                ],
                vec![
                    "dispatch".to_string(),
                    "closewindow".to_string(),
                    "address:0x55a1b2c3d500".to_string(),
                ],
            ]
        );
    }

    #[test]
    fn zero_match_is_refused_and_nothing_dispatched() {
        let mut fake = FakeHyprctl::with_clients(
            r#"[{"address":"0x1000","mapped":true,"hidden":false,"title":"Editor"}]"#,
        );
        let report = apply(
            &mut fake,
            &[request(WindowControlAction::Focus, 4242, "Vanished window")],
        )
        .unwrap();
        assert_eq!(
            report,
            WindowControlReport {
                applied: 0,
                refused_unknown: 1
            }
        );
        assert!(fake.dispatch_calls().is_empty(), "{:?}", fake.calls);
    }

    #[test]
    fn duplicate_title_is_refused_and_nothing_dispatched() {
        let mut fake = FakeHyprctl::with_clients(
            r#"[
                {"address":"0x1000","mapped":true,"hidden":false,"title":"Editor"},
                {"address":"0x2000","mapped":true,"hidden":false,"title":"Editor"}
            ]"#,
        );
        let report = apply(
            &mut fake,
            &[request(WindowControlAction::Close, 4242, "Editor")],
        )
        .unwrap();
        assert_eq!(
            report,
            WindowControlReport {
                applied: 0,
                refused_unknown: 1
            }
        );
        assert!(fake.dispatch_calls().is_empty(), "{:?}", fake.calls);
    }

    #[test]
    fn hidden_and_unmapped_clients_do_not_match() {
        let mut fake = FakeHyprctl::with_clients(
            r#"[
                {"address":"0x1000","mapped":true,"hidden":false,"title":"Editor"},
                {"address":"0x2000","mapped":true,"hidden":true,"title":"Editor"},
                {"address":"0x3000","mapped":false,"hidden":false,"title":"Terminal"}
            ]"#,
        );
        // The hidden "Editor" must not make the live one
        // ambiguous; the unmapped "Terminal" must not match.
        let report = apply(
            &mut fake,
            &[
                request(WindowControlAction::Focus, 4242, "Editor"),
                request(WindowControlAction::Close, 4243, "Terminal"),
            ],
        )
        .unwrap();
        assert_eq!(
            report,
            WindowControlReport {
                applied: 1,
                refused_unknown: 1
            }
        );
        assert_eq!(
            fake.dispatch_calls(),
            vec![vec![
                "dispatch".to_string(),
                "focuswindow".to_string(),
                "address:0x1000".to_string(),
            ]]
        );
    }

    #[test]
    fn title_fallback_initial_title_then_class() {
        let mut fake = FakeHyprctl::with_clients(
            r#"[
                {"address":"0x1000","mapped":true,"hidden":false,
                 "title":"","initialTitle":"Initial Name","class":"app-one"},
                {"address":"0x2000","mapped":true,"hidden":false,
                 "title":"  ","initialTitle":"","class":"app-two"}
            ]"#,
        );
        let report = apply(
            &mut fake,
            &[
                request(WindowControlAction::Focus, 4242, "Initial Name"),
                request(WindowControlAction::Close, 4243, "app-two"),
            ],
        )
        .unwrap();
        assert_eq!(
            report,
            WindowControlReport {
                applied: 2,
                refused_unknown: 0
            }
        );
        assert_eq!(
            fake.dispatch_calls(),
            vec![
                vec![
                    "dispatch".to_string(),
                    "focuswindow".to_string(),
                    "address:0x1000".to_string(),
                ],
                vec![
                    "dispatch".to_string(),
                    "closewindow".to_string(),
                    "address:0x2000".to_string(),
                ],
            ]
        );
    }

    #[test]
    fn sanitized_title_matching() {
        // The feed announces the sanitized title; the raw
        // client title carries tabs/newlines/edge spaces
        // that sanitize to exactly that.
        let mut fake = FakeHyprctl::with_clients(
            "[{\"address\":\"0x1000\",\"mapped\":true,\"hidden\":false,\
              \"title\":\"  Editor\\t notes\\n\"}]",
        );
        let report = apply(
            &mut fake,
            &[request(WindowControlAction::Focus, 4242, "Editor notes")],
        )
        .unwrap();
        assert_eq!(report.applied, 1);
        assert_eq!(fake.dispatch_calls().len(), 1);
    }

    #[test]
    fn malformed_clients_output_is_an_error() {
        for bad in ["not json", "{\"clients\":[]}", "[{\"address\":}]", ""] {
            let mut fake = FakeHyprctl::with_clients(bad);
            let err = apply(
                &mut fake,
                &[request(WindowControlAction::Close, 4242, "Editor")],
            )
            .unwrap_err();
            assert!(err.contains("hyprctl clients -j"), "{bad:?}: {err}");
            assert!(
                fake.dispatch_calls().is_empty(),
                "{bad:?}: {:?}",
                fake.calls
            );
        }
        // Nonzero exit: error names hyprctl and never echoes
        // the output (which may carry titles).
        let mut fake = FakeHyprctl::with_clients("Secret Window Title");
        fake.clients_success = false;
        let err = apply(
            &mut fake,
            &[request(WindowControlAction::Close, 4242, "Editor")],
        )
        .unwrap_err();
        assert!(err.contains("hyprctl clients -j failed"), "{err}");
        assert!(!err.contains("Secret"), "output leaked: {err}");
        assert!(fake.dispatch_calls().is_empty());
    }

    #[test]
    fn invalid_address_is_an_error() {
        for clients in [
            // Not hex.
            r#"[{"address":"banana","mapped":true,"hidden":false,"title":"Editor"}]"#,
            // Zero address.
            r#"[{"address":"0x0","mapped":true,"hidden":false,"title":"Editor"}]"#,
            // Folds to window id 0, as the feed refuses.
            r#"[{"address":"0x0000000100000001","mapped":true,"hidden":false,"title":"Editor"}]"#,
            // Missing address.
            r#"[{"mapped":true,"hidden":false,"title":"Editor"}]"#,
        ] {
            let mut fake = FakeHyprctl::with_clients(clients);
            let err = apply(
                &mut fake,
                &[request(WindowControlAction::Close, 4242, "Editor")],
            )
            .unwrap_err();
            assert!(err.contains("address"), "{clients}: {err}");
            assert!(fake.dispatch_calls().is_empty(), "{clients}");
        }
        // A hidden client is skipped before address
        // validation, exactly as in the feed parser.
        let mut fake = FakeHyprctl::with_clients(
            r#"[
                {"address":"banana","mapped":true,"hidden":true,"title":"Ghost"},
                {"address":"0x1000","mapped":true,"hidden":false,"title":"Editor"}
            ]"#,
        );
        let report = apply(
            &mut fake,
            &[request(WindowControlAction::Focus, 4242, "Editor")],
        )
        .unwrap();
        assert_eq!(report.applied, 1);
    }

    #[test]
    fn dispatch_failure_is_an_error_after_earlier_applied() {
        let mut fake = FakeHyprctl::with_clients(
            r#"[
                {"address":"0x1000","mapped":true,"hidden":false,"title":"Editor"},
                {"address":"0x2000","mapped":true,"hidden":false,"title":"Terminal"}
            ]"#,
        );
        fake.dispatch_fail_at = Some(2);
        let err = apply(
            &mut fake,
            &[
                request(WindowControlAction::Focus, 4242, "Editor"),
                request(WindowControlAction::Close, 4243, "Terminal"),
            ],
        )
        .unwrap_err();
        assert!(err.contains("hyprctl dispatch closewindow failed"), "{err}");
        assert!(
            err.contains("after 1 applied"),
            "earlier dispatch really happened and must be named: {err}"
        );
        assert_eq!(fake.dispatch_calls().len(), 2);
    }

    #[test]
    fn validation_and_empty_batch_never_spawn() {
        let mut panic_runner =
            |_: &[&str]| -> Result<HyprctlOutput, String> { panic!("runner must not be called") };
        assert_eq!(
            apply_with_runner(&[], &mut panic_runner).unwrap(),
            WindowControlReport::default(),
            "empty batch is a no-op success without spawning"
        );
        let err = apply_with_runner(
            &[request(WindowControlAction::Focus, 0, "Editor")],
            &mut panic_runner,
        )
        .unwrap_err();
        assert!(err.contains("window id 0"), "{err}");
        for title in ["", "   "] {
            let err = apply_with_runner(
                &[request(WindowControlAction::Close, 4242, title)],
                &mut panic_runner,
            )
            .unwrap_err();
            assert!(err.contains("empty title"), "{title:?}: {err}");
        }
        for title in ["Edi\ttor", "Edi\ntor", "Editor\u{7}"] {
            let err = apply_with_runner(
                &[request(WindowControlAction::Close, 4242, title)],
                &mut panic_runner,
            )
            .unwrap_err();
            assert!(err.contains("control characters"), "{title:?}: {err}");
        }
        let too_many: Vec<_> = (0..=MAX_WINDOW_CONTROL_REQUESTS)
            .map(|i| request(WindowControlAction::Close, 4242 + i as u32, "Editor"))
            .collect();
        let err = apply_with_runner(&too_many, &mut panic_runner).unwrap_err();
        assert!(err.contains("64"), "{err}");
    }

    #[test]
    fn over_cap_clients_output_is_refused() {
        let mut fake = FakeHyprctl::with_clients("");
        fake.clients_stdout = vec![b' '; MAX_ENUMERATOR_BYTES + 1];
        let err = apply(
            &mut fake,
            &[request(WindowControlAction::Close, 4242, "Editor")],
        )
        .unwrap_err();
        assert!(err.contains("over the"), "{err}");
        assert!(err.contains("hyprctl clients -j"), "{err}");
        assert!(fake.dispatch_calls().is_empty());
    }

    #[test]
    fn runner_error_propagates() {
        let err = apply_with_runner(
            &[request(WindowControlAction::Focus, 4242, "Editor")],
            &mut |_| Err("cannot run hyprctl (/nope/hyprctl): No such file".to_string()),
        )
        .unwrap_err();
        assert!(err.contains("cannot run hyprctl"), "{err}");
    }
}
