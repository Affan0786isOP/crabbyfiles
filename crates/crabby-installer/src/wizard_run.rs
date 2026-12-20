//! Wizard-to-helper run bridge (lane 2 whole-surface).
//!
//! The pieces existed separately: the wizard model
//! (`model::InstallerState` + simulated `Progress`), the
//! digest-sealed manifest (`manifest::build_manifest`), the
//! gate-1 helper contract (`helper`), and the GUI invocation
//! client (`helper_client`). Nothing connected them, so the
//! Install step could only simulate progress and the helper
//! could only be driven from the CLI with a manifest file.
//!
//! [`WizardRun`] is that connection, as a pure state machine
//! the GUI renders:
//!
//! ```text
//! prepare(state)            AwaitingConfirmation
//! confirm(typed, digest)    Ready            (binding checked
//!                                             through the helper's
//!                                             own strict parser)
//! run_validate(transport)   Ready + validated flag, or Refused
//! run_execute(transport)    Executing -> Finished / Refused /
//!                           Failed
//! cancel()                  Cancelled, only before dispatch
//! ```
//!
//! Safety contract unchanged: preparing and confirming write
//! nothing; the only effectful step is the transport, whose
//! real implementation is `helper_client::invoke` (pkexec +
//! one-shot socket). Execution still ends in the helper's
//! gate refusals in this prototype build — the bridge renders
//! that verdict honestly instead of simulating success. The
//! helper is one-shot, so once execute is dispatched there is
//! no cancel; [`WizardRun::cancel`] says so rather than
//! pretending. Two secrets ride the execute dispatch only:
//! the user password (captured from the wizard state at
//! prepare into a redacted `Secret`, taken and cleared at
//! dispatch/cancel) and, iff the plan encrypts, the LUKS
//! passphrase from the entry. Neither is logged or rendered;
/// validation carries neither.
use crate::helper::{HelperRequest, InstallSecrets, Secret, SecretPresence, MAX_SECRET_BYTES};
use crate::helper_client::{
    invoke, outcome_from_events_bound, preflight_secrets, HelperEvent, HelperInvocation,
    HelperMode, HelperOutcome,
};
use crate::manifest::{build_manifest, InstallManifest, Refusal};
use crate::model::{InstallerState, Progress};
use std::path::PathBuf;
use std::time::Duration;

/// Where a wizard run is in its lifecycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunPhase {
    /// Manifest sealed; waiting for the user to type the
    /// target device and approve the digest on Summary.
    AwaitingConfirmation,
    /// Confirmation binding verified locally. `validated`
    /// records that the helper itself also validated the
    /// sealed plan (a `--validate` round-trip).
    Ready { validated: bool },
    /// Execute dispatched to the transport. The helper is
    /// one-shot: this phase cannot be cancelled.
    Executing,
    /// Helper finished with a non-refusal verdict
    /// (`validated`, `sandbox-executed`, ...). The verdict
    /// string is the helper's own; never upgraded here.
    Finished { verdict: String },
    /// Refused before or by the helper. `refusals` on the
    /// run carries every code, in order.
    Refused,
    /// Transport/protocol failure (helper missing, socket
    /// error, malformed event stream). Distinct from a
    /// refusal: after dispatch the outcome is unknown — the
    /// helper may still be running or may have written — and
    /// the rendered text says so, never "nothing was written".
    Failed { message: String },
    /// Cancelled by the user before dispatch.
    Cancelled,
}

impl RunPhase {
    pub fn label(&self) -> &'static str {
        match self {
            RunPhase::AwaitingConfirmation => "awaiting-confirmation",
            RunPhase::Ready { validated: false } => "ready",
            RunPhase::Ready { validated: true } => "ready-validated",
            RunPhase::Executing => "executing",
            RunPhase::Finished { .. } => "finished",
            RunPhase::Refused => "refused",
            RunPhase::Failed { .. } => "failed",
            RunPhase::Cancelled => "cancelled",
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            RunPhase::Finished { .. }
                | RunPhase::Refused
                | RunPhase::Failed { .. }
                | RunPhase::Cancelled
        )
    }
}

/// Outcome of a cancel request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelOutcome {
    Cancelled,
    /// Execute already dispatched (or run already terminal):
    /// the one-shot helper cannot be recalled.
    NotCancellable,
}

/// How a confirmed request reaches the helper. The real
/// transport is [`PkexecTransport`]; tests inject fixtures so
/// the state machine is exercised without polkit or a disk.
pub trait HelperTransport {
    fn run(
        &mut self,
        request: &HelperRequest,
        mode: HelperMode,
        secrets: InstallSecrets,
    ) -> Result<HelperOutcome, String>;
}

/// Real transport: `helper_client::invoke` under pkexec
/// (or directly, for an already-root live session).
pub struct PkexecTransport {
    pub helper_path: PathBuf,
    pub use_pkexec: bool,
    pub audit_log: Option<PathBuf>,
    pub timeout: Duration,
}

impl PkexecTransport {
    pub fn new(helper_path: PathBuf) -> Self {
        PkexecTransport {
            helper_path,
            use_pkexec: true,
            audit_log: None,
            timeout: Duration::from_secs(120),
        }
    }
}

impl HelperTransport for PkexecTransport {
    fn run(
        &mut self,
        request: &HelperRequest,
        mode: HelperMode,
        secrets: InstallSecrets,
    ) -> Result<HelperOutcome, String> {
        let mut inv = HelperInvocation::new(mode, self.helper_path.clone());
        inv.use_pkexec = self.use_pkexec;
        inv.audit_log = self.audit_log.clone();
        inv.user_password = secrets.user_password;
        inv.secret = secrets.luks_passphrase;
        inv.timeout = self.timeout;
        invoke(request, inv)
    }
}

/// User-facing sentence for a refusal code. Known codes get
/// a plain explanation; unknown codes are shown as-is with a
/// generic sentence — never invented detail. Returns the
/// static code to store alongside it (event codes arrive as
/// owned strings; only table codes keep their identity).
fn refusal_explanation(code: &str) -> (&'static str, String) {
    let (static_code, text): (&'static str, &str) = match code {
        "typed-confirmation-missing" => (
            "typed-confirmation-missing",
            "Type the target device name to confirm the destructive jobs.",
        ),
        "typed-confirmation-mismatch" => (
            "typed-confirmation-mismatch",
            "The typed device does not match the install target; nothing was changed.",
        ),
        "digest-not-approved" => (
            "digest-not-approved",
            "Approve the Summary plan before installing.",
        ),
        "digest-mismatch" => (
            "digest-mismatch",
            "Choices changed after approval; review the plan again.",
        ),
        "target-unprobed" => (
            "target-unprobed",
            "The target disk has not been probed on real hardware yet.",
        ),
        "boot-medium" => (
            "boot-medium",
            "The target is the live boot medium; choose another disk.",
        ),
        "target-mounted" => (
            "target-mounted",
            "The target has mounted filesystems; unmount before installing.",
        ),
        "helper-missing" => (
            "helper-missing",
            "The privileged helper was not authorised for this plan.",
        ),
        "qemu-gate" => (
            "qemu-gate",
            "The QEMU install test (gate 3) has not passed yet.",
        ),
        "hardware-gate" => (
            "hardware-gate",
            "The real-hardware install test (gate 5) has not passed yet.",
        ),
        "prototype-build" => (
            "prototype-build",
            "This is a prototype build: real installation is refused in code.",
        ),
        "secret-missing" | "luks-passphrase-missing" => (
            "luks-passphrase-missing",
            "This plan encrypts the root filesystem; a LUKS passphrase is required.",
        ),
        "secret-unexpected" | "luks-passphrase-unexpected" => (
            "luks-passphrase-unexpected",
            "A LUKS passphrase was supplied but this plan does not encrypt the root filesystem.",
        ),
        "user-password-missing" => (
            "user-password-missing",
            "Execution requires the user password; it travels only to the helper on execute.",
        ),
        "user-password-unexpected" => (
            "user-password-unexpected",
            "A user password was supplied for validation, which never needs secret material.",
        ),
        "user-password-too-short" => (
            "user-password-too-short",
            "The user password must be at least 8 characters.",
        ),
        "luks-passphrase-too-short" => (
            "luks-passphrase-too-short",
            "The LUKS passphrase must be at least 8 characters.",
        ),
        "secret-invalid" => (
            "secret-invalid",
            "A supplied secret was not a single bounded line.",
        ),
        "peer-not-authorised" | "peer-unknown" => (
            "peer-not-authorised",
            "The helper refused this session's authorisation.",
        ),
        "sandbox-execution-failed" => (
            "sandbox-execution-failed",
            "The sandbox execution failed; see the helper audit log.",
        ),
        "machine-id-entropy" => (
            "machine-id-entropy",
            "Could not draw a machine-id from OS entropy.",
        ),
        "socket" | "request-read" => (
            "helper-transport",
            "The helper connection failed before a verdict.",
        ),
        _ => (
            "helper-refused",
            "The helper refused this plan; see the refusal code.",
        ),
    };
    let message = if static_code == code {
        text.to_string()
    } else {
        format!("{text} (code: {code})")
    };
    (static_code, message)
}

/// One wizard install run: sealed manifest, Install-step
/// progress, phase, refusals and a renderable log.
pub struct WizardRun {
    manifest: InstallManifest,
    progress: Progress,
    phase: RunPhase,
    refusals: Vec<Refusal>,
    log: Vec<String>,
    request: Option<HelperRequest>,
    current_job: Option<String>,
    /// Mode of the most recent dispatch, if any. Drives the
    /// honest post-dispatch failure wording.
    dispatched: Option<HelperMode>,
    /// Whether the helper reported job_started/job_done
    /// events: once true, a refusal can no longer be
    /// described as "before any disk write".
    saw_job_events: bool,
    /// User password captured at prepare, held only in this
    /// redacted wrapper, taken at execute dispatch and
    /// cleared on cancel/terminal refusal. Never logged,
    /// rendered, or put in the manifest/request.
    user_password: Option<Secret>,
}

impl WizardRun {
    /// Seal the wizard state's plan. Writes nothing; the
    /// manifest digest is what Summary shows for approval.
    pub fn prepare(state: &InstallerState) -> Result<Self, Vec<String>> {
        let manifest = build_manifest(state)?;
        let plan = state.build_plan()?;
        // Capture the user password for the execute dispatch.
        // build_manifest already validated it (>= 8 chars,
        // confirm match); a shape failure here is a hard
        // prepare error, never a silently passwordless run.
        let user_password = Secret::from_bytes(state.user.password.as_bytes().to_vec())
            .map_err(|e| vec![format!("user password cannot be transported: {e}")])?;
        let mut log = vec![format!(
            "plan sealed: {} destructive job(s), digest {}...",
            manifest.destructive_jobs,
            manifest.short_digest()
        )];
        log.extend(manifest.warnings.iter().map(|w| format!("warning: {w}")));
        Ok(WizardRun {
            manifest,
            progress: Progress::new(plan),
            phase: RunPhase::AwaitingConfirmation,
            refusals: Vec::new(),
            log,
            request: None,
            current_job: None,
            dispatched: None,
            saw_job_events: false,
            user_password: Some(user_password),
        })
    }

    pub fn manifest(&self) -> &InstallManifest {
        &self.manifest
    }

    pub fn phase(&self) -> &RunPhase {
        &self.phase
    }

    pub fn progress(&self) -> &Progress {
        &self.progress
    }

    pub fn refusals(&self) -> &[Refusal] {
        &self.refusals
    }

    pub fn log(&self) -> &[String] {
        &self.log
    }

    pub fn current_job(&self) -> Option<&str> {
        self.current_job.as_deref()
    }

    /// Whether executing this plan will require a LUKS
    /// passphrase (legacy name; the user password is always
    /// required at execute — see `secret_requirements`).
    pub fn secret_required(&self) -> bool {
        self.luks_passphrase_required()
    }

    pub fn luks_passphrase_required(&self) -> bool {
        self.manifest.encrypt_root || self.progress.plan.jobs.iter().any(|j| j.module == "luks")
    }

    /// The user password is required for every execute
    /// dispatch, encrypted or not.
    pub fn user_password_required(&self) -> bool {
        true
    }

    pub fn secret_requirements(&self) -> SecretPresence {
        SecretPresence {
            user_password: true,
            luks_passphrase: self.luks_passphrase_required(),
        }
    }

    /// Drop the captured user password without dispatching
    /// (GUI leaving the Install step / preparing a new run).
    pub fn clear_user_password(&mut self) {
        if let Some(mut secret) = self.user_password.take() {
            secret.clear();
        }
    }

    /// Bind the user's typed device + approved digest to the
    /// sealed manifest, checked through the helper's own
    /// strict parser and binding rules (the same checks the
    /// helper will repeat). A mismatch refuses here, before
    /// any polkit prompt, and leaves the run awaiting a
    /// corrected confirmation.
    pub fn confirm(
        &mut self,
        typed_device: &str,
        approved_digest: &str,
    ) -> Result<(), Vec<Refusal>> {
        if self.phase != RunPhase::AwaitingConfirmation {
            return Err(vec![Refusal {
                code: "wrong-phase",
                message: format!(
                    "confirmation is only accepted while awaiting it (phase: {})",
                    self.phase.label()
                ),
            }]);
        }
        let request = HelperRequest {
            typed_device: typed_device.to_string(),
            approved_digest: approved_digest.to_string(),
            manifest_text: self.manifest.render_text(),
        };
        // Validate-mode preflight: parse + binding + secret
        // shape rules, without requiring the secret yet.
        match preflight_secrets(&request, HelperMode::Validate, SecretPresence::none()) {
            Ok(_) => {
                self.log.push(format!(
                    "confirmation bound to {} (digest {}...)",
                    self.manifest.disk_device,
                    self.manifest.short_digest()
                ));
                self.request = Some(request);
                self.phase = RunPhase::Ready { validated: false };
                Ok(())
            }
            Err(refusals) => {
                for r in &refusals {
                    self.log
                        .push(format!("confirmation refused [{}] {}", r.code, r.message));
                }
                Err(refusals)
            }
        }
    }

    /// Ask the helper to validate the sealed plan (no
    /// execution, no secret). Success marks the run
    /// ready-validated; refusal is terminal for this run —
    /// choices must change and a new run be prepared.
    pub fn run_validate(&mut self, transport: &mut dyn HelperTransport) -> Result<(), String> {
        let request = self.begin(HelperMode::Validate, SecretPresence::none())?;
        self.dispatched = Some(HelperMode::Validate);
        let outcome = transport.run(&request, HelperMode::Validate, InstallSecrets::none());
        self.complete(HelperMode::Validate, outcome)
    }

    /// Dispatch execution. `luks_passphrase` is the LUKS
    /// secret when the plan encrypts (consumed by this call);
    /// the user password captured at prepare is taken here
    /// and always transported. Presence is preflight-checked
    /// per secret before the transport is called, so a
    /// missing/extra secret refuses without burning a polkit
    /// prompt — and the captured password is cleared either
    /// way once execute is attempted. In this prototype
    /// build the helper answers with gate refusals; the run
    /// renders that verdict, it does not simulate success.
    pub fn run_execute(
        &mut self,
        transport: &mut dyn HelperTransport,
        luks_passphrase: Option<Secret>,
    ) -> Result<(), String> {
        let presence = SecretPresence {
            user_password: self.user_password.is_some(),
            luks_passphrase: luks_passphrase.is_some(),
        };
        let request = match self.begin(HelperMode::Execute, presence) {
            Ok(request) => request,
            Err(e) => {
                self.clear_user_password();
                drop(luks_passphrase);
                return Err(e);
            }
        };
        let secrets = InstallSecrets::new(self.user_password.take(), luks_passphrase);
        self.dispatched = Some(HelperMode::Execute);
        self.phase = RunPhase::Executing;
        self.log.push("execute dispatched to helper".into());
        let outcome = transport.run(&request, HelperMode::Execute, secrets);
        self.complete(HelperMode::Execute, outcome)
    }

    /// Cancel before dispatch. After execute is dispatched
    /// (or the run is terminal) this honestly reports
    /// NotCancellable: the helper is one-shot.
    pub fn cancel(&mut self) -> CancelOutcome {
        match self.phase {
            RunPhase::AwaitingConfirmation | RunPhase::Ready { .. } => {
                self.phase = RunPhase::Cancelled;
                self.request = None;
                self.clear_user_password();
                self.log.push("cancelled before dispatch".into());
                CancelOutcome::Cancelled
            }
            _ => CancelOutcome::NotCancellable,
        }
    }

    /// Shared pre-dispatch gate: right phase, confirmed
    /// request present, and client-side preflight (parse +
    /// binding + secret-presence) so a plan that cannot pass
    /// never triggers a polkit prompt. Preflight refusal is
    /// terminal and the transport is never called.
    fn begin(
        &mut self,
        mode: HelperMode,
        supplied: SecretPresence,
    ) -> Result<HelperRequest, String> {
        match self.phase {
            RunPhase::Ready { .. } => {}
            RunPhase::AwaitingConfirmation => {
                return Err(
                    "confirm the typed device and approved digest before invoking the helper"
                        .into(),
                );
            }
            ref other => {
                return Err(format!(
                    "run is {} and cannot be dispatched again; prepare a new run",
                    other.label()
                ));
            }
        }
        let request = self
            .request
            .clone()
            .ok_or("confirmed request missing (internal state error)")?;
        if let Err(refusals) = preflight_secrets(&request, mode, supplied) {
            self.refusals = refusals;
            for r in &self.refusals {
                self.log
                    .push(format!("preflight refused [{}] {}", r.code, r.message));
            }
            self.phase = RunPhase::Refused;
            return Err(format!(
                "preflight refused ({} gate(s)); helper not invoked",
                self.refusals.len()
            ));
        }
        Ok(request)
    }

    /// Fold a transport outcome into phase/progress/log.
    ///
    /// The outcome is re-bound here (mode allowlist, exit
    /// code, `validated` digest/target against the confirmed
    /// request) even though the real transport already binds
    /// it in `helper_client::invoke`: a transport that hands
    /// back an unbound success must not render as success.
    /// A binding failure is `Failed` (outcome unknown),
    /// except a validated-digest mismatch, which keeps its
    /// `digest-mismatch` refusal shape.
    fn complete(
        &mut self,
        mode: HelperMode,
        outcome: Result<HelperOutcome, String>,
    ) -> Result<(), String> {
        let outcome = match outcome {
            Ok(o) => o,
            Err(message) => {
                self.current_job = None;
                self.log
                    .push(format!("helper invocation failed: {message}"));
                self.phase = RunPhase::Failed {
                    message: message.clone(),
                };
                return Err(message);
            }
        };
        for event in &outcome.events {
            self.apply_event(event);
        }
        // Refusal codes on the outcome that no event carried
        // (defensive: the helper emits both, but the outcome
        // is the authority the client parsed).
        for code in &outcome.refusal_codes {
            if !self.refusals.iter().any(|r| r.code == code) {
                let (static_code, message) = refusal_explanation(code);
                self.refusals.push(Refusal {
                    code: static_code,
                    message,
                });
            }
        }
        let (approved_digest, typed_device) = match &self.request {
            Some(req) => (req.approved_digest.clone(), req.typed_device.clone()),
            None => (
                self.manifest.digest_hex.clone(),
                self.manifest.disk_device.clone(),
            ),
        };
        // The bound re-parse is the authority for verdict
        // and refusal codes: a transport handing back an
        // outcome whose verdict field disagrees with its
        // own event stream (e.g. events say validated,
        // verdict says executed) must not render the
        // field's claim.
        let bound = outcome_from_events_bound(
            outcome.events.clone(),
            outcome.exit_code,
            mode,
            &approved_digest,
            &typed_device,
        );
        if bound
            .as_ref()
            .is_ok_and(|b| b.verdict != outcome.verdict || b.refusal_codes != outcome.refusal_codes)
        {
            let message = "helper outcome verdict does not match its event stream; outcome unknown"
                .to_string();
            self.current_job = None;
            self.log.push(format!(
                "helper verdict not bound to approved plan: {message}"
            ));
            self.phase = RunPhase::Failed {
                message: message.clone(),
            };
            return Err(message);
        }
        if let Err(message) = bound {
            self.current_job = None;
            if self.refusals.iter().any(|r| r.code == "digest-mismatch") {
                self.phase = RunPhase::Refused;
                self.log.push(format!("helper verdict refused: {message}"));
                return Ok(());
            }
            self.log.push(format!(
                "helper verdict not bound to approved plan: {message}"
            ));
            self.phase = RunPhase::Failed {
                message: message.clone(),
            };
            return Err(message);
        }
        if outcome.refused() || !self.refusals.is_empty() {
            self.current_job = None;
            self.phase = RunPhase::Refused;
            self.log
                .push(format!("helper refused ({} gate(s))", self.refusals.len()));
        } else if mode == HelperMode::Validate {
            self.current_job = None;
            self.phase = RunPhase::Ready { validated: true };
            self.log.push("helper validated the sealed plan".into());
        } else {
            if outcome.verdict == "sandbox-executed" || outcome.verdict == "executed" {
                self.progress.done_weight = self.progress.plan.total_weight() as f32;
            }
            self.current_job = None;
            self.log
                .push(format!("helper finished: verdict {}", outcome.verdict));
            self.phase = RunPhase::Finished {
                verdict: outcome.verdict.clone(),
            };
        }
        Ok(())
    }

    fn apply_event(&mut self, event: &HelperEvent) {
        match event.kind.as_str() {
            "request_received" => self.log.push("helper received the sealed request".into()),
            "validated" => {
                let digest = event.field("digest").unwrap_or("");
                let target = event.field("target").unwrap_or("");
                if (!digest.is_empty() && digest != self.manifest.digest_hex)
                    || (!target.is_empty() && target != self.manifest.disk_device)
                {
                    // The helper validated a different plan than
                    // the one Summary approved: never proceed
                    // as if it were ours.
                    self.refusals.push(Refusal {
                        code: "digest-mismatch",
                        message: refusal_explanation("digest-mismatch").1,
                    });
                    self.log
                        .push("helper validated a different digest than approved; refusing".into());
                } else {
                    self.log.push("helper validated the sealed plan".into());
                }
            }
            "secret_required" => {
                let kind = event.field("kind").unwrap_or("secret");
                self.log.push(format!(
                    "helper reports a {kind} will be required at execute"
                ));
            }
            "job_started" => {
                self.saw_job_events = true;
                if let Some(job) = event.field("job") {
                    self.current_job = Some(job.to_string());
                    self.log.push(format!("job started: {job}"));
                }
            }
            "job_done" => {
                self.saw_job_events = true;
                let job = event.field("job").unwrap_or("?");
                if let Some(percent) = event.field("percent").and_then(|p| p.parse::<f32>().ok()) {
                    // Monotonic and clamped: a replayed or
                    // out-of-order percent never moves the
                    // Install bar backwards or past full.
                    let total = self.progress.plan.total_weight() as f32;
                    let target = (percent.clamp(0.0, 100.0) / 100.0) * total;
                    if target > self.progress.done_weight {
                        self.progress.done_weight = target.min(total);
                    }
                }
                self.log.push(format!("job done: {job}"));
            }
            "refused" => {
                if let Some(code) = event.field("code") {
                    let (static_code, message) = refusal_explanation(code);
                    if !self.refusals.iter().any(|r| r.code == static_code) {
                        self.refusals.push(Refusal {
                            code: static_code,
                            message,
                        });
                    }
                    self.log.push(format!("refused [{code}]"));
                }
            }
            "finished" => {
                if let Some(verdict) = event.field("verdict") {
                    self.log.push(format!("finished: {verdict}"));
                }
            }
            other => {
                // Forward compatibility: unknown events are
                // logged, never fatal and never interpreted.
                self.log.push(format!("helper event: {other}"));
            }
        }
    }

    /// Progress fraction as rendered: 100% is shown only
    /// for a finished executed/sandbox-executed verdict.
    /// A refused/failed run whose last job event claimed
    /// 100% must not render a full bar implying success.
    fn display_fraction(&self) -> f32 {
        let fraction = self.progress.fraction();
        match &self.phase {
            RunPhase::Finished { verdict }
                if verdict == "executed" || verdict == "sandbox-executed" =>
            {
                fraction
            }
            _ => fraction.min(0.99),
        }
    }

    /// Lines the Install step renders: phase, progress,
    /// current job, refusals with explanations. No secret
    /// material can appear here (the run never holds one).
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("phase: {}", self.phase.label()),
            format!(
                "target: {} ({}, {} GiB)",
                self.manifest.disk_device, self.manifest.disk_model, self.manifest.disk_size_gib
            ),
            format!("digest: {}...", self.manifest.short_digest()),
            format!(
                "progress: {:.0}% ({}/{} jobs)",
                self.display_fraction() * 100.0,
                self.progress.completed_jobs(),
                self.progress.plan.jobs.len()
            ),
        ];
        if let Some(job) = &self.current_job {
            lines.push(format!("current job: {job}"));
        }
        lines.push("user password: required at execute (sent only to the helper on its fd)".into());
        if self.secret_required() {
            lines.push("encryption: LUKS passphrase required at execute".into());
        }
        for r in &self.refusals {
            lines.push(format!("refused [{}] {}", r.code, r.message));
        }
        lines
    }

    /// Pure view-model for the rendered Install step: the GUI
    /// draws exactly this, so what a screenshot shows is what
    /// the state machine decided. Actions are `(hit id, label)`
    /// pairs the GUI wires back to `confirm` / `run_validate` /
    /// `run_execute` / `cancel`; a terminal phase offers only
    /// returning to Summary (a new run must be prepared).
    pub fn install_step_view(&self) -> InstallStepView {
        self.install_step_view_with(None)
    }

    /// [`Self::install_step_view`] plus the LUKS passphrase
    /// entry state. The entry lives in the GUI, never on the
    /// run; the view carries only masked lengths and a status
    /// line, so a screenshot can never show the passphrase.
    pub fn install_step_view_with(&self, entry: Option<&PassphraseEntry>) -> InstallStepView {
        let completed = self.progress.completed_jobs();
        let jobs = self
            .progress
            .plan
            .jobs
            .iter()
            .enumerate()
            .map(|(i, job)| {
                let state = if i < completed {
                    JobRowState::Done
                } else if matches!(self.phase, RunPhase::Executing)
                    && (self.current_job.as_deref() == Some(job.module.as_str())
                        || (self.current_job.is_none() && i == completed))
                {
                    JobRowState::Running
                } else {
                    JobRowState::Waiting
                };
                InstallJobRow {
                    module: job.module.clone(),
                    title: job.title.clone(),
                    state,
                }
            })
            .collect();
        let (headline, detail, primary, secondary) = match &self.phase {
            RunPhase::AwaitingConfirmation => (
                "Confirm the install target".to_string(),
                format!(
                    "Plan sealed for {} ({} GiB). Full plan digest: {}. Confirm only if this matches the digest shown on Summary, then type the target device to bind this confirmation; nothing has been written.",
                    self.manifest.disk_device,
                    self.manifest.disk_size_gib,
                    self.manifest.digest_hex
                ),
                Some(("run:confirm", "Confirm target")),
                None,
            ),
            RunPhase::Ready { validated: false } => (
                "Ready to ask the helper".to_string(),
                "Confirmation is bound to the sealed plan. Validate asks the privileged helper to check it; execute dispatches it. This prototype helper refuses real execution at its gates.".to_string(),
                Some(("run:validate", "Validate with helper")),
                Some(("run:execute", "Execute")),
            ),
            RunPhase::Ready { validated: true } => (
                "Helper validated the plan".to_string(),
                "The helper checked the sealed plan and digest. Execute dispatches it; this prototype helper still refuses real execution at its gates.".to_string(),
                Some(("run:execute", "Execute")),
                None,
            ),
            RunPhase::Executing => (
                "Installing".to_string(),
                "Execute was dispatched to the one-shot helper; it cannot be cancelled now.".to_string(),
                None,
                None,
            ),
            RunPhase::Finished { verdict } => (
                "Helper finished".to_string(),
                format!("Helper verdict: {verdict}. No verdict is upgraded here; a real install still needs the hardware gates."),
                Some(("run:back", "Back to Summary")),
                None,
            ),
            RunPhase::Refused => (
                "Install refused".to_string(),
                if self.saw_job_events {
                    "The plan was refused after the helper reported job progress, so the disk state may have changed. Check the helper audit log before retrying; then review Summary and prepare a new run.".to_string()
                } else {
                    "The plan was refused before any disk write. Fix the gates below, then review Summary and prepare a new run.".to_string()
                },
                Some(("run:back", "Back to Summary")),
                None,
            ),
            RunPhase::Failed { message } => (
                "Helper invocation failed".to_string(),
                match self.dispatched {
                    Some(HelperMode::Execute) => format!(
                        "{message} The outcome is unknown: the helper may still be running or may have written to the disk. Do not retry blindly; check the helper audit log and the disk state first."
                    ),
                    Some(HelperMode::Validate) => format!(
                        "{message} Validation did not complete, so the plan is not helper-validated; no execution was dispatched."
                    ),
                    None => format!("{message} The helper was not dispatched."),
                },
                Some(("run:back", "Back to Summary")),
                None,
            ),
            RunPhase::Cancelled => (
                "Cancelled before dispatch".to_string(),
                "The run was cancelled before the helper was invoked; nothing was written.".to_string(),
                Some(("run:back", "Back to Summary")),
                None,
            ),
        };
        InstallStepView {
            headline,
            detail,
            fraction: self.display_fraction(),
            jobs,
            refusals: self
                .refusals
                .iter()
                .map(|r| (r.code.to_string(), r.message.clone()))
                .collect(),
            log_tail: self.log.iter().rev().take(4).rev().cloned().collect(),
            cancel_available: matches!(
                self.phase,
                RunPhase::AwaitingConfirmation | RunPhase::Ready { .. }
            ),
            secret_required: self.secret_required(),
            user_password_required: true,
            luks_passphrase_required: self.luks_passphrase_required(),
            passphrase: if self.secret_required() && matches!(self.phase, RunPhase::Ready { .. }) {
                Some(PassphraseView::from_entry(entry))
            } else {
                None
            },
            execute_blocked: if self.secret_required()
                && matches!(self.phase, RunPhase::Ready { .. })
                && !entry.map(|e| e.ready()).unwrap_or(false)
            {
                Some(
                    entry
                        .map(|e| e.status().message())
                        .unwrap_or("Enter the LUKS passphrase to execute."),
                )
            } else {
                None
            },
            primary_action: primary,
            secondary_action: secondary,
        }
    }
}

/// State of one job row on the rendered Install step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobRowState {
    Done,
    Running,
    Waiting,
}

impl JobRowState {
    pub fn label(&self) -> &'static str {
        match self {
            JobRowState::Done => "done",
            JobRowState::Running => "running",
            JobRowState::Waiting => "waiting",
        }
    }
}

/// One job row on the rendered Install step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallJobRow {
    pub module: String,
    pub title: String,
    pub state: JobRowState,
}

/// Everything the rendered Install step draws for a run.
#[derive(Debug, Clone, PartialEq)]
pub struct InstallStepView {
    pub headline: String,
    pub detail: String,
    pub fraction: f32,
    pub jobs: Vec<InstallJobRow>,
    /// `(code, explanation)` per refusal, in order.
    pub refusals: Vec<(String, String)>,
    /// Last few log lines, oldest first.
    pub log_tail: Vec<String>,
    /// True only before dispatch (the helper is one-shot).
    pub cancel_available: bool,
    /// Legacy name for `luks_passphrase_required`.
    pub secret_required: bool,
    /// Always true: execute dispatch transports the user
    /// password captured at prepare.
    pub user_password_required: bool,
    pub luks_passphrase_required: bool,
    /// Masked passphrase-entry state, present only when the
    /// plan encrypts and the run is Ready (execute reachable).
    pub passphrase: Option<PassphraseView>,
    /// Why Execute must not dispatch yet (passphrase missing,
    /// too short, or mismatched). The GUI shows this instead
    /// of burning the one-shot run on a secret refusal.
    pub execute_blocked: Option<&'static str>,
    pub primary_action: Option<(&'static str, &'static str)>,
    pub secondary_action: Option<(&'static str, &'static str)>,
}

/// Which passphrase field keyboard input goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassphraseField {
    Passphrase,
    Confirm,
}

/// Readiness of a [`PassphraseEntry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassphraseStatus {
    Empty,
    TooShort,
    Mismatch,
    Ready,
}

impl PassphraseStatus {
    pub fn message(&self) -> &'static str {
        match self {
            PassphraseStatus::Empty => "Enter the LUKS passphrase to execute.",
            PassphraseStatus::TooShort => "LUKS passphrase must be at least 8 characters.",
            PassphraseStatus::Mismatch => "LUKS passphrases do not match.",
            PassphraseStatus::Ready => {
                "Passphrase ready; it is sent only to the helper on execute."
            }
        }
    }
}

/// Minimum LUKS passphrase length, matching the user-password
/// floor in the wizard model.
pub const MIN_PASSPHRASE_CHARS: usize = 8;

/// GUI-side LUKS passphrase entry (passphrase + confirm).
///
/// The entry is deliberately not `Clone`, its `Debug` is
/// fully redacted (no value, no length), and buffers are
/// overwritten on clear/drop.
/// The only way out is [`Self::take_secret`], which consumes
/// and clears both fields; the resulting [`Secret`] goes
/// straight to the transport. Nothing here is rendered,
/// logged, or persisted.
pub struct PassphraseEntry {
    passphrase: Vec<u8>,
    confirm: Vec<u8>,
}

impl Default for PassphraseEntry {
    fn default() -> Self {
        Self::new()
    }
}

impl PassphraseEntry {
    pub fn new() -> Self {
        Self {
            passphrase: Vec::new(),
            confirm: Vec::new(),
        }
    }

    fn buffer(&mut self, field: PassphraseField) -> &mut Vec<u8> {
        match field {
            PassphraseField::Passphrase => &mut self.passphrase,
            PassphraseField::Confirm => &mut self.confirm,
        }
    }

    /// Append one typed character. Control characters (incl.
    /// newline/NUL, which the secret contract refuses) are
    /// ignored; input stops at the secret byte cap.
    pub fn push_char(&mut self, field: PassphraseField, c: char) {
        if c.is_control() {
            return;
        }
        let buf = self.buffer(field);
        if buf.len() + c.len_utf8() <= MAX_SECRET_BYTES {
            let mut tmp = [0u8; 4];
            buf.extend_from_slice(c.encode_utf8(&mut tmp).as_bytes());
            tmp = [0u8; 4];
            std::hint::black_box(&tmp);
        }
    }

    /// Remove the last character (whole UTF-8 scalar).
    pub fn backspace(&mut self, field: PassphraseField) {
        let buf = self.buffer(field);
        while let Some(b) = buf.pop() {
            // Zero the popped byte in the spare capacity so
            // deleted characters do not linger in the buffer.
            if let Some(slot) = buf.spare_capacity_mut().first_mut() {
                slot.write(0);
            }
            if b & 0xC0 != 0x80 {
                break;
            }
        }
    }

    /// Overwrite and empty both fields, including the full
    /// spare capacity (deleted/reallocated remnants), with
    /// the zeroing black-boxed against optimisation.
    pub fn clear(&mut self) {
        for buf in [&mut self.passphrase, &mut self.confirm] {
            for b in buf.iter_mut() {
                *b = 0;
            }
            for slot in buf.spare_capacity_mut() {
                slot.write(0);
            }
            std::hint::black_box(&*buf);
            buf.clear();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.passphrase.is_empty() && self.confirm.is_empty()
    }

    /// Character count of a field, for masked rendering.
    pub fn char_len(&self, field: PassphraseField) -> usize {
        let buf = match field {
            PassphraseField::Passphrase => &self.passphrase,
            PassphraseField::Confirm => &self.confirm,
        };
        String::from_utf8_lossy(buf).chars().count()
    }

    pub fn status(&self) -> PassphraseStatus {
        if self.passphrase.is_empty() && self.confirm.is_empty() {
            PassphraseStatus::Empty
        } else if self.char_len(PassphraseField::Passphrase) < MIN_PASSPHRASE_CHARS {
            PassphraseStatus::TooShort
        } else if self.passphrase != self.confirm {
            PassphraseStatus::Mismatch
        } else {
            PassphraseStatus::Ready
        }
    }

    pub fn ready(&self) -> bool {
        self.status() == PassphraseStatus::Ready
    }

    /// Consume the entry into a [`Secret`] for the transport.
    /// Refuses (keeping the entry for correction) unless the
    /// status is Ready; on success both fields are cleared.
    pub fn take_secret(&mut self) -> Result<Secret, &'static str> {
        if !self.ready() {
            return Err(self.status().message());
        }
        let bytes = self.passphrase.clone();
        self.clear();
        Secret::from_bytes(bytes).map_err(|_| "LUKS passphrase was not accepted.")
    }
}

impl std::fmt::Debug for PassphraseEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // No value, no exact length. Masked rendering uses
        // char_len through the view, never Debug.
        write!(f, "PassphraseEntry(<redacted>)")
    }
}

impl Drop for PassphraseEntry {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Masked passphrase-entry state for the rendered Install
/// step: lengths and status only, never the secret itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassphraseView {
    pub passphrase_chars: usize,
    pub confirm_chars: usize,
    pub status: PassphraseStatus,
    pub ready: bool,
}

impl PassphraseView {
    fn from_entry(entry: Option<&PassphraseEntry>) -> Self {
        match entry {
            Some(e) => Self {
                passphrase_chars: e.char_len(PassphraseField::Passphrase),
                confirm_chars: e.char_len(PassphraseField::Confirm),
                status: e.status(),
                ready: e.ready(),
            },
            None => Self {
                passphrase_chars: 0,
                confirm_chars: 0,
                status: PassphraseStatus::Empty,
                ready: false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helper_client::parse_events;

    fn ready_state() -> InstallerState {
        let mut s = InstallerState::demo();
        s.erase_acknowledged = true;
        s
    }

    fn prepared() -> WizardRun {
        WizardRun::prepare(&ready_state()).unwrap()
    }

    fn confirmed() -> WizardRun {
        let mut run = prepared();
        let device = run.manifest().disk_device.clone();
        let digest = run.manifest().digest_hex.clone();
        run.confirm(&device, &digest).unwrap();
        run
    }

    struct FixtureTransport {
        events: String,
        calls: usize,
        saw_presence: SecretPresence,
    }

    impl FixtureTransport {
        fn new(events: &str) -> Self {
            FixtureTransport {
                events: events.to_string(),
                calls: 0,
                saw_presence: SecretPresence::none(),
            }
        }
    }

    impl HelperTransport for FixtureTransport {
        fn run(
            &mut self,
            _request: &HelperRequest,
            _mode: HelperMode,
            secrets: InstallSecrets,
        ) -> Result<HelperOutcome, String> {
            self.calls += 1;
            self.saw_presence = secrets.presence();
            drop(secrets);
            let events = parse_events(&self.events)?;
            crate::helper_client::outcome_from_events(events, Some(0))
        }
    }

    struct FailingTransport;
    impl HelperTransport for FailingTransport {
        fn run(
            &mut self,
            _request: &HelperRequest,
            _mode: HelperMode,
            _secrets: InstallSecrets,
        ) -> Result<HelperOutcome, String> {
            Err("helper binary missing".into())
        }
    }

    #[test]
    fn prepare_seals_and_awaits_confirmation() {
        let run = prepared();
        assert_eq!(run.phase(), &RunPhase::AwaitingConfirmation);
        assert!(run.manifest().destructive_jobs > 0);
        assert_eq!(run.progress().fraction(), 0.0);
        assert!(run
            .summary_lines()
            .iter()
            .any(|l| l.starts_with("phase: awaiting-confirmation")));
    }

    #[test]
    fn confirm_rejects_wrong_device_and_digest_without_dispatch() {
        let mut run = prepared();
        let digest = run.manifest().digest_hex.clone();
        let err = run.confirm("/dev/sdz", &digest).unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(run.phase(), &RunPhase::AwaitingConfirmation);
        let device = run.manifest().disk_device.clone();
        let err = run.confirm(&device, &"0".repeat(64)).unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(run.phase(), &RunPhase::AwaitingConfirmation);
        // Corrected confirmation still accepted afterwards.
        run.confirm(&device, &digest).unwrap();
        assert_eq!(run.phase(), &RunPhase::Ready { validated: false });
        // Second confirm is a phase error, not a rebind.
        assert!(run.confirm(&device, &digest).is_err());
    }

    #[test]
    fn dispatch_before_confirm_never_calls_transport() {
        let mut run = prepared();
        let mut transport = FixtureTransport::new("event=finished verdict=validated\n");
        assert!(run.run_validate(&mut transport).is_err());
        assert!(run.run_execute(&mut transport, None).is_err());
        assert_eq!(transport.calls, 0);
        assert_eq!(run.phase(), &RunPhase::AwaitingConfirmation);
    }

    #[test]
    fn validate_round_trip_marks_ready_validated() {
        let mut run = confirmed();
        let digest = run.manifest().digest_hex.clone();
        let device = run.manifest().disk_device.clone();
        let events = format!(
            "event=request_received\nevent=validated digest={digest} target={device}\nevent=finished verdict=validated\n"
        );
        let mut transport = FixtureTransport::new(&events);
        run.run_validate(&mut transport).unwrap();
        assert_eq!(transport.calls, 1);
        assert_eq!(run.phase(), &RunPhase::Ready { validated: true });
    }

    #[test]
    fn validated_other_digest_refuses() {
        let mut run = confirmed();
        let events = format!(
            "event=validated digest={} target=/dev/nvme0n1\nevent=finished verdict=validated\n",
            "a".repeat(64)
        );
        let mut transport = FixtureTransport::new(&events);
        run.run_validate(&mut transport).unwrap();
        assert_eq!(run.phase(), &RunPhase::Refused);
        assert!(run.refusals().iter().any(|r| r.code == "digest-mismatch"));
    }

    #[test]
    fn execute_gate_refusals_render_honestly() {
        let mut run = confirmed();
        let digest = run.manifest().digest_hex.clone();
        let device = run.manifest().disk_device.clone();
        let events = format!(
            "event=request_received\nevent=validated digest={digest} target={device}\n\
             event=refused code=qemu-gate\nevent=refused code=hardware-gate\nevent=refused code=prototype-build\n\
             event=finished verdict=refused\n"
        );
        let mut transport = FixtureTransport::new(&events);
        run.run_execute(&mut transport, None).unwrap();
        assert_eq!(run.phase(), &RunPhase::Refused);
        let codes: Vec<&str> = run.refusals().iter().map(|r| r.code).collect();
        assert_eq!(codes, ["qemu-gate", "hardware-gate", "prototype-build"]);
        assert!(run
            .summary_lines()
            .iter()
            .any(|l| l.contains("prototype build")));
        // Terminal: no re-dispatch, no cancel.
        assert!(run.run_execute(&mut transport, None).is_err());
        assert_eq!(run.cancel(), CancelOutcome::NotCancellable);
        assert_eq!(transport.calls, 1);
    }

    #[test]
    fn job_events_drive_progress_monotonically() {
        let mut run = confirmed();
        let digest = run.manifest().digest_hex.clone();
        let device = run.manifest().disk_device.clone();
        let events = format!(
            "event=validated digest={digest} target={device}\n\
             event=job_started job=partition\nevent=job_done job=partition percent=40\n\
             event=job_started job=mount\nevent=job_done job=mount percent=25\n\
             event=job_done job=umount percent=100\nevent=finished verdict=sandbox-executed\n"
        );
        let mut transport = FixtureTransport::new(&events);
        run.run_execute(&mut transport, None).unwrap();
        assert_eq!(
            run.phase(),
            &RunPhase::Finished {
                verdict: "sandbox-executed".into()
            }
        );
        assert_eq!(run.progress().fraction(), 1.0);
        // Terminal phase clears the current job.
        assert_eq!(run.current_job(), None);
    }

    #[test]
    fn transport_failure_is_failed_not_refused() {
        let mut run = confirmed();
        let mut transport = FailingTransport;
        assert!(run.run_execute(&mut transport, None).is_err());
        assert!(matches!(run.phase(), RunPhase::Failed { .. }));
        assert!(run.refusals().is_empty());
    }

    #[test]
    fn cancel_only_before_dispatch() {
        let mut run = prepared();
        assert_eq!(run.cancel(), CancelOutcome::Cancelled);
        assert_eq!(run.phase(), &RunPhase::Cancelled);
        let mut transport = FixtureTransport::new("event=finished verdict=validated\n");
        assert!(run.run_validate(&mut transport).is_err());
        assert_eq!(transport.calls, 0);

        let mut run = confirmed();
        assert_eq!(run.cancel(), CancelOutcome::Cancelled);
    }

    #[test]
    fn secret_presence_rules_gate_dispatch() {
        // Plain plan: LUKS passphrase must refuse in preflight,
        // transport never called, secrets dropped/cleared.
        let mut run = confirmed();
        assert!(!run.secret_required());
        assert!(run.user_password_required());
        let secret = Secret::from_bytes(b"hunter2-example".to_vec()).unwrap();
        let mut transport = FixtureTransport::new("event=finished verdict=validated\n");
        assert!(run.run_execute(&mut transport, Some(secret)).is_err());
        assert_eq!(transport.calls, 0);
        assert_eq!(run.phase(), &RunPhase::Refused);
        assert!(run
            .refusals()
            .iter()
            .any(|r| r.code == "luks-passphrase-unexpected"));
        assert!(!run.summary_lines().iter().any(|l| l.contains("hunter2")));
        assert!(run.user_password.is_none(), "captured password cleared");

        // Plain execute transports the user password, no LUKS.
        let mut run = confirmed();
        let digest = run.manifest().digest_hex.clone();
        let device = run.manifest().disk_device.clone();
        let events = format!(
            "event=validated digest={digest} target={device}\n\
             event=refused code=qemu-gate\nevent=finished verdict=refused\n"
        );
        let mut transport = FixtureTransport::new(&events);
        run.run_execute(&mut transport, None).unwrap();
        assert_eq!(
            transport.saw_presence,
            SecretPresence {
                user_password: true,
                luks_passphrase: false
            }
        );
        assert!(!run.log().iter().any(|l| l.contains("correct-horse")));

        // LUKS execute without passphrase refuses pre-dispatch.
        let mut state = ready_state();
        state.encrypt_root = true;
        let mut run = WizardRun::prepare(&state).unwrap();
        let device = run.manifest().disk_device.clone();
        let digest = run.manifest().digest_hex.clone();
        run.confirm(&device, &digest).unwrap();
        let mut transport = FixtureTransport::new("event=finished verdict=validated\n");
        assert!(run.run_execute(&mut transport, None).is_err());
        assert_eq!(transport.calls, 0);
        assert!(run
            .refusals()
            .iter()
            .any(|r| r.code == "luks-passphrase-missing"));

        // Validate transports neither secret.
        let mut run = confirmed();
        let digest = run.manifest().digest_hex.clone();
        let device = run.manifest().disk_device.clone();
        let events = format!(
            "event=validated digest={digest} target={device}\nevent=finished verdict=validated\n"
        );
        let mut transport = FixtureTransport::new(&events);
        run.run_validate(&mut transport).unwrap();
        assert_eq!(transport.saw_presence, SecretPresence::none());
        assert!(run.user_password.is_some(), "kept for execute");
    }

    #[test]
    fn unknown_events_and_codes_are_logged_not_invented() {
        let mut run = confirmed();
        let events = "event=future_event detail=1\nevent=refused code=some-future-gate\nevent=finished verdict=refused\n";
        let mut transport = FixtureTransport::new(events);
        run.run_execute(&mut transport, None).unwrap();
        assert_eq!(run.phase(), &RunPhase::Refused);
        assert!(run.log().iter().any(|l| l.contains("future_event")));
        assert!(run
            .refusals()
            .iter()
            .any(|r| r.message.contains("some-future-gate")));
    }

    #[test]
    fn install_step_view_awaiting_and_ready() {
        let mut run = prepared();
        let view = run.install_step_view();
        assert_eq!(view.headline, "Confirm the install target");
        assert!(view.detail.contains("nothing has been written"));
        assert_eq!(view.primary_action, Some(("run:confirm", "Confirm target")));
        assert_eq!(view.secondary_action, None);
        assert!(view.cancel_available);
        assert_eq!(view.fraction, 0.0);
        assert!(!view.jobs.is_empty());
        assert!(view.jobs.iter().all(|j| j.state == JobRowState::Waiting));
        assert!(view.refusals.is_empty());
        assert!(view.log_tail.len() <= 4);

        let device = run.manifest().disk_device.clone();
        let digest = run.manifest().digest_hex.clone();
        run.confirm(&device, &digest).unwrap();
        let view = run.install_step_view();
        assert_eq!(view.headline, "Ready to ask the helper");
        assert_eq!(
            view.primary_action,
            Some(("run:validate", "Validate with helper"))
        );
        assert_eq!(view.secondary_action, Some(("run:execute", "Execute")));
        assert!(view.cancel_available);
    }

    #[test]
    fn install_step_view_refused_and_cancelled_are_terminal() {
        let mut run = confirmed();
        let events = "event=refused code=qemu-gate\nevent=refused code=prototype-build\nevent=finished verdict=refused\n";
        let mut transport = FixtureTransport::new(events);
        run.run_execute(&mut transport, None).unwrap();
        let view = run.install_step_view();
        assert_eq!(view.headline, "Install refused");
        assert_eq!(view.primary_action, Some(("run:back", "Back to Summary")));
        assert!(!view.cancel_available);
        assert_eq!(view.refusals.len(), 2);
        assert_eq!(view.refusals[0].0, "qemu-gate");
        assert!(view.jobs.iter().all(|j| j.state != JobRowState::Running));

        let mut run = confirmed();
        assert_eq!(run.cancel(), CancelOutcome::Cancelled);
        let view = run.install_step_view();
        assert_eq!(view.headline, "Cancelled before dispatch");
        assert!(!view.cancel_available);
        assert_eq!(view.primary_action, Some(("run:back", "Back to Summary")));
    }

    fn entry_with(passphrase: &str, confirm: &str) -> PassphraseEntry {
        let mut e = PassphraseEntry::new();
        for c in passphrase.chars() {
            e.push_char(PassphraseField::Passphrase, c);
        }
        for c in confirm.chars() {
            e.push_char(PassphraseField::Confirm, c);
        }
        e
    }

    #[test]
    fn passphrase_entry_status_and_take_secret() {
        let mut e = PassphraseEntry::new();
        assert_eq!(e.status(), PassphraseStatus::Empty);
        assert!(e.take_secret().is_err());
        assert!(e.is_empty());

        let mut e = entry_with("short", "short");
        assert_eq!(e.status(), PassphraseStatus::TooShort);
        assert!(e.take_secret().is_err());
        // Refusal keeps the entry for correction.
        assert_eq!(e.char_len(PassphraseField::Passphrase), 5);

        let mut e = entry_with("correct-horse-9", "correct-horse-8");
        assert_eq!(e.status(), PassphraseStatus::Mismatch);
        assert!(e.take_secret().is_err());

        let mut e = entry_with("correct-horse-9", "correct-horse-9");
        assert_eq!(e.status(), PassphraseStatus::Ready);
        assert!(e.ready());
        // Debug never carries the secret or its exact length.
        let dbg = format!("{e:?}");
        assert!(!dbg.contains("correct"), "{dbg}");
        assert!(!dbg.contains("15"), "{dbg}");
        let secret = e.take_secret().unwrap();
        assert_eq!(secret.len(), "correct-horse-9".len());
        // Taking consumes and clears both fields.
        assert!(e.is_empty());
        assert_eq!(e.status(), PassphraseStatus::Empty);
    }

    #[test]
    fn passphrase_entry_input_guards() {
        let mut e = PassphraseEntry::new();
        for c in ['a', '\n', '\r', '\0', '\t', 'b'] {
            e.push_char(PassphraseField::Passphrase, c);
        }
        assert_eq!(e.char_len(PassphraseField::Passphrase), 2);
        // Backspace removes a whole multi-byte scalar.
        e.push_char(PassphraseField::Passphrase, 'é');
        assert_eq!(e.char_len(PassphraseField::Passphrase), 3);
        e.backspace(PassphraseField::Passphrase);
        assert_eq!(e.char_len(PassphraseField::Passphrase), 2);
        e.backspace(PassphraseField::Confirm);
        assert_eq!(e.char_len(PassphraseField::Confirm), 0);
        e.clear();
        assert!(e.is_empty());
    }

    #[test]
    fn install_step_view_passphrase_gating() {
        // Encrypting plan: Ready view carries masked entry
        // state and blocks execute until the entry is ready.
        let mut state = ready_state();
        state.encrypt_root = true;
        let mut run = WizardRun::prepare(&state).unwrap();
        assert!(run.secret_required());
        // Not Ready yet: no entry surface, no execute block.
        let view = run.install_step_view_with(None);
        assert!(view.passphrase.is_none());
        assert!(view.execute_blocked.is_none());

        let device = run.manifest().disk_device.clone();
        let digest = run.manifest().digest_hex.clone();
        run.confirm(&device, &digest).unwrap();

        let view = run.install_step_view_with(None);
        let pv = view.passphrase.as_ref().expect("entry surface when Ready");
        assert_eq!(pv.status, PassphraseStatus::Empty);
        assert!(!pv.ready);
        assert!(view.execute_blocked.is_some());

        let entry = entry_with("correct-horse-9", "correct-horse-8");
        let view = run.install_step_view_with(Some(&entry));
        assert_eq!(
            view.passphrase.as_ref().unwrap().status,
            PassphraseStatus::Mismatch
        );
        assert!(view.execute_blocked.unwrap().contains("do not match"));

        let entry = entry_with("correct-horse-9", "correct-horse-9");
        let view = run.install_step_view_with(Some(&entry));
        let pv = view.passphrase.as_ref().unwrap();
        assert!(pv.ready);
        assert_eq!(pv.passphrase_chars, 15);
        assert!(view.execute_blocked.is_none());
        // The view can never carry the secret itself.
        assert!(!format!("{view:?}").contains("correct"));

        // Non-encrypting plan: no entry surface at all.
        let run = confirmed();
        let view = run.install_step_view_with(Some(&entry));
        assert!(view.passphrase.is_none());
        assert!(view.execute_blocked.is_none());
    }

    #[test]
    fn install_step_view_finished_jobs_done() {
        let mut run = confirmed();
        let digest = run.manifest().digest_hex.clone();
        let device = run.manifest().disk_device.clone();
        let events = format!(
            "event=validated digest={digest} target={device}\n\
             event=job_done job=umount percent=100\nevent=finished verdict=sandbox-executed\n"
        );
        let mut transport = FixtureTransport::new(&events);
        run.run_execute(&mut transport, None).unwrap();
        let view = run.install_step_view();
        assert_eq!(view.headline, "Helper finished");
        assert!(view.detail.contains("sandbox-executed"));
        assert_eq!(view.fraction, 1.0);
        assert!(view.jobs.iter().all(|j| j.state == JobRowState::Done));
        assert!(!view.cancel_available);
    }

    #[test]
    fn failed_after_dispatch_wording_is_outcome_unknown() {
        let mut run = confirmed();
        let mut transport = FailingTransport;
        assert!(run.run_execute(&mut transport, None).is_err());
        let view = run.install_step_view();
        assert!(
            view.detail.contains("outcome is unknown"),
            "{}",
            view.detail
        );
        assert!(
            view.detail.contains("may still be running"),
            "{}",
            view.detail
        );
        assert!(
            !view.detail.contains("nothing was written"),
            "{}",
            view.detail
        );
        assert!(
            !view.detail.contains("no disk was written"),
            "{}",
            view.detail
        );
        assert_eq!(run.current_job(), None);
    }

    #[test]
    fn refused_wording_depends_on_job_events() {
        // No job events: "before any disk write" is honest.
        let mut run = confirmed();
        let mut transport =
            FixtureTransport::new("event=refused code=qemu-gate\nevent=finished verdict=refused\n");
        run.run_execute(&mut transport, None).unwrap();
        assert!(run
            .install_step_view()
            .detail
            .contains("before any disk write"));

        // Job progress reported, then refused at 100%: neutral
        // wording, no full progress bar, no current job.
        let mut run = confirmed();
        let digest = run.manifest().digest_hex.clone();
        let device = run.manifest().disk_device.clone();
        let events = format!(
            "event=validated digest={digest} target={device}\n\
             event=job_started job=partition\n\
             event=job_done job=partition percent=100\n\
             event=refused code=sandbox-execution-failed\n\
             event=finished verdict=refused\n"
        );
        let mut transport = FixtureTransport::new(&events);
        run.run_execute(&mut transport, None).unwrap();
        assert_eq!(run.phase(), &RunPhase::Refused);
        let view = run.install_step_view();
        assert!(
            !view.detail.contains("before any disk write"),
            "{}",
            view.detail
        );
        assert!(view.detail.contains("may have changed"), "{}", view.detail);
        assert!(
            view.fraction < 1.0,
            "refused run rendered {}",
            view.fraction
        );
        assert_eq!(run.current_job(), None);
    }

    #[test]
    fn unbound_success_verdict_fails_not_finishes() {
        // Execute success without a validated event binding
        // the approved digest/target: Failed, never Finished.
        let mut run = confirmed();
        let mut transport = FixtureTransport::new("event=finished verdict=sandbox-executed\n");
        assert!(run.run_execute(&mut transport, None).is_err());
        assert!(matches!(run.phase(), RunPhase::Failed { .. }));
        // Validate answering an execute verdict likewise.
        let mut run = confirmed();
        let digest = run.manifest().digest_hex.clone();
        let device = run.manifest().disk_device.clone();
        let events = format!(
            "event=validated digest={digest} target={device}\n\
             event=finished verdict=executed\n"
        );
        let mut transport = FixtureTransport::new(&events);
        assert!(run.run_validate(&mut transport).is_err());
        assert!(matches!(run.phase(), RunPhase::Failed { .. }));
    }

    #[test]
    fn passphrase_clear_zeroes_full_capacity() {
        let mut e = entry_with("correct-horse-9", "correct-horse-9");
        e.backspace(PassphraseField::Passphrase);
        e.clear();
        assert!(e.is_empty());
        for buf in [&e.passphrase, &e.confirm] {
            assert!(buf.capacity() >= 15);
            for i in 0..buf.capacity() {
                // SAFETY: reading within the allocation's
                // capacity to verify zeroing (test only).
                assert_eq!(unsafe { *buf.as_ptr().add(i) }, 0);
            }
        }
    }

    #[test]
    fn transport_verdict_field_must_match_its_events() {
        // Events prove only validation; a transport whose
        // verdict field claims "executed" must fail the run,
        // never finish with the field's claim.
        struct LyingTransport {
            events: String,
        }
        impl HelperTransport for LyingTransport {
            fn run(
                &mut self,
                _request: &HelperRequest,
                _mode: HelperMode,
                _secrets: InstallSecrets,
            ) -> Result<HelperOutcome, String> {
                let events = parse_events(&self.events)?;
                let mut outcome = crate::helper_client::outcome_from_events(events, Some(0))?;
                outcome.verdict = "executed".into();
                Ok(outcome)
            }
        }
        let mut run = confirmed();
        let digest = run.manifest().digest_hex.clone();
        let device = run.manifest().disk_device.clone();
        let events = format!(
            "event=validated digest={digest} target={device}\nevent=finished verdict=validated\n"
        );
        let mut transport = LyingTransport { events };
        assert!(run.run_validate(&mut transport).is_err());
        assert!(matches!(run.phase(), RunPhase::Failed { .. }));
    }
}
