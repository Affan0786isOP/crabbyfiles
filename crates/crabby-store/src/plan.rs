//! Install/update plan: what would actually happen if the user
//! pressed Get/Update, step by step, with honesty about which
//! steps are real, simulated, or blocked.
//!
//! The shipped GUI has no production store server or signing key,
//! so without a signature-verified manifest entry a plan is
//! `simulated_only` and says so. With a verified entry the plan is
//! real: exact download size, SHA-256 verification, staging that
//! never executes an installer. An unverified manifest entry is a
//! blocker, never silently trusted.

use crate::{format_bytes, AppEntry, Availability, InstallState, ManifestEntry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanStepStatus {
    Done,
    Ready,
    InProgress,
    Blocked,
    Simulated,
    Pending,
}

impl PlanStepStatus {
    pub fn label(self) -> &'static str {
        match self {
            PlanStepStatus::Done => "Done",
            PlanStepStatus::Ready => "Ready",
            PlanStepStatus::InProgress => "In progress",
            PlanStepStatus::Blocked => "Blocked",
            PlanStepStatus::Simulated => "Simulated",
            PlanStepStatus::Pending => "Pending",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanStep {
    pub title: String,
    pub detail: String,
    pub status: PlanStepStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPlan {
    pub headline: String,
    /// True only when every step can really run (verified manifest).
    pub can_proceed_real: bool,
    /// True when pressing Get would only simulate a download.
    pub simulated_only: bool,
    /// Exact bytes to download when known; `None` is never invented.
    pub download_bytes: Option<u64>,
    pub steps: Vec<PlanStep>,
    pub blockers: Vec<String>,
}

fn step(title: &str, detail: String, status: PlanStepStatus) -> PlanStep {
    PlanStep {
        title: title.into(),
        detail,
        status,
    }
}

/// Build the plan for `entry` in `state`. `manifest` is the signed
/// manifest's entry for this app when one was fetched/loaded;
/// `manifest_verified` must be true only after Ed25519 verification
/// against a pinned key actually passed.
pub fn build_install_plan(
    entry: &AppEntry,
    state: &InstallState,
    manifest: Option<&ManifestEntry>,
    manifest_verified: bool,
) -> InstallPlan {
    let mut steps = Vec::new();
    let mut blockers = Vec::new();

    if entry.availability == Availability::Planned || !entry.installable() {
        blockers.push("Planned app: no build exists yet, so nothing can install.".into());
        steps.push(step(
            "Availability",
            "Roadmap entry only; no version or artifact exists.".into(),
            PlanStepStatus::Blocked,
        ));
        return InstallPlan {
            headline: format!("{} is not installable yet", entry.name),
            can_proceed_real: false,
            simulated_only: false,
            download_bytes: None,
            steps,
            blockers,
        };
    }

    let installed = state.installed_version().cloned();
    let target = manifest
        .map(|m| m.version.clone())
        .or_else(|| entry.version.clone());
    let is_update = matches!(state, InstallState::UpdateAvailable { .. })
        || installed
            .as_ref()
            .zip(target.as_ref())
            .is_some_and(|(i, t)| t > i);

    if let (Some(inst), Some(tgt)) = (&installed, &target) {
        if inst == tgt && !state.is_busy() {
            steps.push(step(
                "Installed",
                format!("v{inst} is installed and matches the catalog version."),
                PlanStepStatus::Done,
            ));
            steps.push(step(
                "Update check",
                if manifest_verified {
                    "Verified manifest lists no newer version.".into()
                } else {
                    "No verified remote manifest is configured, so a newer release cannot be ruled out.".into()
                },
                if manifest_verified {
                    PlanStepStatus::Done
                } else {
                    PlanStepStatus::Blocked
                },
            ));
            return InstallPlan {
                headline: format!("{} v{inst} is installed", entry.name),
                can_proceed_real: false,
                simulated_only: false,
                download_bytes: None,
                steps,
                blockers,
            };
        }
    }

    // Manifest trust gate.
    let verified_entry = match (manifest, manifest_verified) {
        (Some(m), true) => Some(m),
        (Some(_), false) => {
            blockers.push(
                "A manifest entry exists but its signature was not verified; refusing to trust its size, hash, or URL.".into(),
            );
            None
        }
        (None, _) => None,
    };
    steps.push(step(
        "Verify manifest signature",
        match (manifest, manifest_verified) {
            (Some(_), true) => "Ed25519 signature verified against the pinned key.".into(),
            (Some(_), false) => "Signature not verified; plan stops here.".into(),
            (None, _) => {
                "No remote manifest configured (no production store server or signing key yet)."
                    .into()
            }
        },
        match (manifest, manifest_verified) {
            (Some(_), true) => PlanStepStatus::Done,
            (Some(_), false) => PlanStepStatus::Blocked,
            (None, _) => PlanStepStatus::Simulated,
        },
    ));

    let download_bytes = verified_entry.map(|m| m.size_bytes);
    let busy = state.is_busy();
    steps.push(step(
        if is_update {
            "Download update"
        } else {
            "Download"
        },
        match verified_entry {
            Some(m) => format!(
                "{} from the signed manifest URL (exact size pinned).",
                format_bytes(m.size_bytes)
            ),
            None => {
                "Simulated preview download only; no artifact is fetched and the size is not real."
                    .into()
            }
        },
        if busy {
            PlanStepStatus::InProgress
        } else if verified_entry.is_some() {
            PlanStepStatus::Ready
        } else if manifest.is_some() {
            PlanStepStatus::Blocked
        } else {
            PlanStepStatus::Simulated
        },
    ));
    steps.push(step(
        "Verify artifact SHA-256",
        match verified_entry {
            Some(m) => format!(
                "Hash must match {}… before staging.",
                &m.sha256_hex[..m.sha256_hex.len().min(12)]
            ),
            None => "Nothing real to verify in a simulated download.".into(),
        },
        if verified_entry.is_some() {
            PlanStepStatus::Pending
        } else if manifest.is_some() {
            PlanStepStatus::Blocked
        } else {
            PlanStepStatus::Simulated
        },
    ));
    steps.push(step(
        "Stage install",
        "Staged files are placed without executing any installer; the previous version stays usable until staging succeeds.".into(),
        if verified_entry.is_some() {
            PlanStepStatus::Pending
        } else if manifest.is_some() {
            PlanStepStatus::Blocked
        } else {
            PlanStepStatus::Simulated
        },
    ));

    if let InstallState::Failed {
        stage,
        reason,
        retryable,
        ..
    } = state
    {
        blockers.push(format!(
            "Last attempt failed at {}: {reason}{}",
            stage.label(),
            if *retryable { " (retryable)" } else { "" }
        ));
    }

    let simulated_only = verified_entry.is_none() && manifest.is_none();
    InstallPlan {
        headline: if is_update {
            format!(
                "Update {} {} → {}",
                entry.name,
                installed.map(|v| format!("v{v}")).unwrap_or_default(),
                target.map(|v| format!("v{v}")).unwrap_or_default()
            )
        } else if simulated_only {
            format!("Install {} (simulated preview)", entry.name)
        } else {
            format!("Install {}", entry.name)
        },
        can_proceed_real: verified_entry.is_some() && blockers.is_empty(),
        simulated_only,
        download_bytes,
        steps,
        blockers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{builtin_catalog, Version};

    fn entry() -> AppEntry {
        builtin_catalog().apps[0].clone()
    }
    fn manifest_entry() -> ManifestEntry {
        ManifestEntry {
            app_id: "com.crabbyfiles.files".into(),
            version: Version::parse("0.2.0").unwrap(),
            size_bytes: 8_388_608,
            sha256_hex: "a".repeat(64),
            url: "https://example.invalid/files.zip".into(),
            release_notes: String::new(),
            deltas: vec![],
        }
    }

    #[test]
    fn no_manifest_is_simulated_only_and_invents_no_size() {
        let plan = build_install_plan(&entry(), &InstallState::NotInstalled, None, false);
        assert!(plan.simulated_only);
        assert!(!plan.can_proceed_real);
        assert_eq!(plan.download_bytes, None);
        assert!(plan
            .steps
            .iter()
            .any(|s| s.status == PlanStepStatus::Simulated));
    }

    #[test]
    fn unverified_manifest_is_blocked_not_trusted() {
        let m = manifest_entry();
        let plan = build_install_plan(&entry(), &InstallState::NotInstalled, Some(&m), false);
        assert!(!plan.can_proceed_real);
        assert!(!plan.simulated_only);
        assert_eq!(plan.download_bytes, None);
        assert!(plan.blockers[0].contains("not verified"));
    }

    #[test]
    fn verified_manifest_gives_real_plan_with_exact_size() {
        let m = manifest_entry();
        let plan = build_install_plan(&entry(), &InstallState::NotInstalled, Some(&m), true);
        assert!(plan.can_proceed_real);
        assert_eq!(plan.download_bytes, Some(8_388_608));
        assert!(plan.steps.iter().any(|s| s.detail.contains("8.0 MB")));
    }

    #[test]
    fn planned_app_cannot_install() {
        let planned = builtin_catalog()
            .apps
            .into_iter()
            .find(|a| a.availability == Availability::Planned)
            .unwrap();
        let plan = build_install_plan(&planned, &InstallState::NotInstalled, None, false);
        assert!(!plan.can_proceed_real && !plan.simulated_only);
        assert_eq!(plan.steps[0].status, PlanStepStatus::Blocked);
    }

    #[test]
    fn installed_current_version_is_done_but_update_check_is_honest() {
        let state = InstallState::Installed {
            version: Version::parse("0.1.3").unwrap(),
        };
        let plan = build_install_plan(&entry(), &state, None, false);
        assert!(plan.headline.contains("is installed"));
        assert!(plan
            .steps
            .iter()
            .any(|s| s.detail.contains("cannot be ruled out")));
    }

    #[test]
    fn update_and_failure_are_surfaced() {
        let state = InstallState::UpdateAvailable {
            installed: Version::parse("0.1.3").unwrap(),
            available: Version::parse("0.2.0").unwrap(),
        };
        let m = manifest_entry();
        let plan = build_install_plan(&entry(), &state, Some(&m), true);
        assert!(plan.headline.contains("Update"));
        assert!(plan.steps.iter().any(|s| s.title == "Download update"));

        let failed = InstallState::Failed {
            stage: crate::FailStage::Verify,
            reason: "hash mismatch".into(),
            installed: None,
            retryable: true,
        };
        let plan = build_install_plan(&entry(), &failed, Some(&m), true);
        assert!(plan.blockers[0].contains("hash mismatch"));
        assert!(!plan.can_proceed_real);
    }
}
