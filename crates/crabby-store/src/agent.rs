//! Semantic agent API: a UI-free facade over the catalog /
//! install state machine for agents and automation, following
//! the suite pattern (crabby-paint / crabby-clipboard):
//! explicit permissions, confirmation for destructive control
//! actions, and an audit entry for every control attempt.
//!
//! Safety shape (install/update is the destructive surface):
//! - Default is read-only catalog/installed state.
//! - There is deliberately **no** way to inject bare state
//!   machine events (`VerificationPassed`, `InstallFinished`,
//!   `set_installed`, ...). An agent install must present
//!   artifact bytes that verify (size + SHA-256) against an
//!   entry in a manifest whose Ed25519 signature verified
//!   against the host-pinned public key, on the expected
//!   channel, no older than the last manifest this facade
//!   accepted (anti-rollback/replay). Downgrades and
//!   same-version reinstalls over an installed app are refused.
//! - With no pinned key configured, manifest loading and
//!   installs are refused outright (the shipped app pins no
//!   production key yet and must keep saying so).
//! - Honest scope: this drives the install *state machine*
//!   after real signature/hash verification. There is still
//!   no network downloader or on-disk installer in P1, and
//!   audit entries say so; wiring staged install must keep
//!   this verification order (manifest -> artifact -> install).
//!
//! Library facade only, not a network service / MCP endpoint.
//! A future MCP transport must authenticate the caller and map
//! tools onto these methods, not bypass them.

use std::path::Path;

use crate::{
    apply_update_offers, builtin_catalog, check_updates, load_signed_manifest_file,
    verify_artifact, Catalog, InstallState, Manifest, Store, StoreEvent, UpdateOffer,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_control: false,
            require_confirmation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub at_unix: i64,
    pub action: String,
    pub detail: String,
    pub ok: bool,
    pub undo_note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub requires_confirmation: bool,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppView {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub installable: bool,
    pub state: String,
}

pub struct AgentApi {
    pub catalog: Catalog,
    pub store: Store,
    /// Host-pinned Ed25519 public key; `None` = no installs.
    pinned_key: Option<[u8; 32]>,
    expected_channel: String,
    /// Newest manifest `generated_at` accepted so far
    /// (fixed-width UTC, lexical = chronological).
    last_manifest_at: Option<String>,
    verified_manifest: Option<Manifest>,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(
        pinned_key: Option<[u8; 32]>,
        expected_channel: impl Into<String>,
        permissions: AgentPermissions,
    ) -> Self {
        Self {
            catalog: builtin_catalog(),
            store: Store::new(),
            pinned_key,
            expected_channel: expected_channel.into(),
            last_manifest_at: None,
            verified_manifest: None,
            permissions,
            audit: Vec::new(),
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
            undo_note: undo.to_string(),
        });
    }

    pub fn search(&self, query: &str) -> Result<Vec<AppView>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the catalog".into());
        }
        Ok(self
            .catalog
            .search(query, None)
            .into_iter()
            .take(200)
            .map(|a| AppView {
                id: a.id.clone(),
                name: a.name.clone(),
                version: a.version.as_ref().map(|v| v.to_string()),
                installable: a.installable(),
                state: self.store.state(&a.id).chip_label(),
            })
            .collect())
    }

    pub fn installed(&self) -> Result<Vec<(String, String)>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the catalog".into());
        }
        Ok(self
            .store
            .installed()
            .into_iter()
            .map(|(id, v)| (id.clone(), v.to_string()))
            .collect())
    }

    /// Update offers from the last verified manifest, if any.
    pub fn update_offers(&self) -> Result<Vec<UpdateOffer>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the catalog".into());
        }
        let Some(manifest) = &self.verified_manifest else {
            return Ok(Vec::new());
        };
        let installed: Vec<(String, crate::Version)> = self
            .store
            .installed()
            .into_iter()
            .map(|(id, v)| (id.clone(), v.clone()))
            .collect();
        Ok(check_updates(&installed, manifest))
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let control_reason = if !self.permissions.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if self.pinned_key.is_none() {
            "permission denied: no pinned signing key configured by host".to_string()
        } else if self.permissions.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        let control_allowed = self.permissions.can_control && self.pinned_key.is_some();
        let mk = |name, description, allowed, confirmation, reason: String| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation: confirmation,
            reason,
        };
        vec![
            mk(
                "search",
                "Search the catalog",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "installed",
                "Installed apps/versions",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "update_offers",
                "Offers from last verified manifest",
                self.permissions.can_read,
                false,
                read_reason,
            ),
            mk(
                "load_manifest",
                "Load + verify a signed manifest file",
                control_allowed,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "install",
                "Install/update from verified manifest + artifact bytes",
                control_allowed,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "uninstall",
                "Uninstall an app (state machine)",
                self.permissions.can_control,
                self.permissions.require_confirmation,
                if self.permissions.can_control {
                    control_reason
                } else {
                    "permission denied: agent has read-only access".into()
                },
            ),
        ]
    }

    fn gate(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        if self.permissions.require_confirmation && !confirmed {
            self.log(
                now,
                action,
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        Ok(())
    }

    /// Load a signed manifest file and accept it only if the
    /// signature verifies against the pinned key, the channel
    /// matches, and it is not older than the last accepted
    /// manifest (replay/rollback protection). On acceptance,
    /// update offers are applied to the registry.
    pub fn load_manifest(
        &mut self,
        path: &Path,
        confirmed: bool,
        now: i64,
    ) -> Result<usize, String> {
        self.gate("load_manifest", confirmed, now)?;
        let Some(key) = self.pinned_key else {
            self.log(
                now,
                "load_manifest",
                "refused: no pinned signing key".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: no pinned signing key configured by host".into());
        };
        let manifest = match load_signed_manifest_file(path, &key) {
            Ok(m) => m,
            Err(e) => {
                self.log(
                    now,
                    "load_manifest",
                    format!("{}: {e}", path.display()),
                    false,
                    "no state changed",
                );
                return Err(e.to_string());
            }
        };
        if manifest.channel != self.expected_channel {
            self.log(
                now,
                "load_manifest",
                format!(
                    "refused: channel {:?} != expected {:?}",
                    manifest.channel, self.expected_channel
                ),
                false,
                "no state changed",
            );
            return Err(format!(
                "manifest channel {:?} is not the expected {:?}",
                manifest.channel, self.expected_channel
            ));
        }
        if let Some(last) = &self.last_manifest_at {
            if manifest.generated_at < *last {
                self.log(
                    now,
                    "load_manifest",
                    format!(
                        "refused: manifest {} older than last accepted {last} (rollback)",
                        manifest.generated_at
                    ),
                    false,
                    "no state changed",
                );
                return Err(
                    "manifest is older than the last accepted manifest; refusing rollback".into(),
                );
            }
        }
        let entries = manifest.entries.len();
        let installed: Vec<(String, crate::Version)> = self
            .store
            .installed()
            .into_iter()
            .map(|(id, v)| (id.clone(), v.clone()))
            .collect();
        let offers = check_updates(&installed, &manifest);
        let known: Vec<String> = self.catalog.apps.iter().map(|a| a.id.clone()).collect();
        apply_update_offers(&mut self.store, &offers, &known);
        self.log(
            now,
            "load_manifest",
            format!(
                "{}: channel {} generated {} entries {entries}, {} update offers",
                path.display(),
                manifest.channel,
                manifest.generated_at,
                offers.len()
            ),
            true,
            "loading a newer manifest supersedes this one",
        );
        self.last_manifest_at = Some(manifest.generated_at.clone());
        self.verified_manifest = Some(manifest);
        Ok(entries)
    }

    /// Install or update `app_id` from artifact bytes that must
    /// verify against the accepted manifest. No downgrade, no
    /// same-version reinstall over an installed app, no app
    /// outside the catalog. Drives the state machine through
    /// download/verify/install only after verification passes.
    pub fn install(
        &mut self,
        app_id: &str,
        artifact: &[u8],
        confirmed: bool,
        now: i64,
    ) -> Result<InstallState, String> {
        self.gate("install", confirmed, now)?;
        let refuse = |api: &mut Self, detail: String| -> String {
            api.log(now, "install", detail.clone(), false, "no state changed");
            detail
        };
        if self.catalog.get(app_id).is_none() {
            return Err(refuse(
                self,
                format!("refused: {app_id:?} is not in the catalog"),
            ));
        }
        let Some(manifest) = &self.verified_manifest else {
            return Err(refuse(self, "refused: no verified manifest loaded".into()));
        };
        let Some(entry) = manifest.entry(app_id).cloned() else {
            return Err(refuse(
                self,
                format!("refused: no manifest entry for {app_id:?}"),
            ));
        };
        if let Some(installed) = self.store.state(app_id).installed_version().cloned() {
            if entry.version <= installed {
                return Err(refuse(self, format!("refused: manifest version {} is not newer than installed {installed} (no downgrade/reinstall)", entry.version)));
            }
        }
        if !verify_artifact(artifact, &entry) {
            return Err(refuse(self, format!("refused: artifact for {app_id:?} failed size/SHA-256 verification against signed manifest")));
        }
        // Verified: now drive the state machine. If a transition
        // is illegal (e.g. busy), surface it and audit the failure.
        let steps = [
            StoreEvent::RequestInstall {
                target: entry.version.clone(),
                total_bytes: entry.size_bytes,
            },
            StoreEvent::DownloadStarted,
            StoreEvent::DownloadProgressed {
                downloaded: entry.size_bytes,
            },
            StoreEvent::DownloadFinished,
            StoreEvent::VerificationPassed,
            StoreEvent::InstallFinished,
        ];
        let mut state = self.store.state(app_id);
        for step in steps {
            match self.store.apply(app_id, step) {
                Ok(s) => state = s,
                Err(e) => {
                    self.log(
                        now,
                        "install",
                        format!("{app_id} {}: {e}", entry.version),
                        false,
                        "state machine may be mid-install; dismiss/cancel via host UI",
                    );
                    return Err(e.to_string());
                }
            }
        }
        self.log(now, "install", format!("{app_id} {} verified (signed manifest + artifact SHA-256) and marked installed; P1 state machine only, no on-disk installer yet", entry.version), true, "uninstall to undo");
        Ok(state)
    }

    pub fn uninstall(
        &mut self,
        app_id: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<InstallState, String> {
        self.gate("uninstall", confirmed, now)?;
        if self.catalog.get(app_id).is_none() {
            self.log(
                now,
                "uninstall",
                format!("refused: {app_id:?} is not in the catalog"),
                false,
                "no state changed",
            );
            return Err(format!("{app_id:?} is not in the catalog"));
        }
        let result = self
            .store
            .apply(app_id, StoreEvent::RequestUninstall)
            .and_then(|_| self.store.apply(app_id, StoreEvent::UninstallFinished));
        match result {
            Ok(state) => {
                self.log(
                    now,
                    "uninstall",
                    format!("{app_id} uninstalled (P1 state machine only)"),
                    true,
                    "reinstall from a verified manifest to undo",
                );
                Ok(state)
            }
            Err(e) => {
                self.log(
                    now,
                    "uninstall",
                    format!("{app_id}: {e}"),
                    false,
                    "no state changed",
                );
                Err(e.to_string())
            }
        }
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ManifestEntry, SignedManifest, Version};

    const SEED: [u8; 32] = [7u8; 32];
    const ARTIFACT: &[u8] = b"fake-crabbyfiles-artifact-bytes";

    fn manifest_file(dir: &Path, generated_at: &str, channel: &str) -> std::path::PathBuf {
        let manifest = Manifest {
            channel: channel.into(),
            generated_at: generated_at.into(),
            entries: vec![ManifestEntry {
                app_id: "com.crabbyfiles.files".into(),
                version: Version::parse("0.1.4").unwrap(),
                size_bytes: ARTIFACT.len() as u64,
                sha256_hex: crate::hex_encode(&foundation::crypto::sha256(ARTIFACT)),
                url: "https://crabbyfiles.com/releases/crabbyfiles-0.1.4.zip".into(),
                release_notes: "Bug fixes".into(),
                deltas: Vec::new(),
            }],
        };
        let signed = SignedManifest::sign(manifest, &SEED).unwrap();
        // ':' in the timestamp is an invalid Windows filename.
        let stamp = generated_at.replace(':', "-");
        let path = dir.join(format!("manifest-{stamp}-{channel}.txt"));
        std::fs::write(&path, signed.to_text()).unwrap();
        path
    }

    #[test]
    fn read_only_and_no_key_no_install() {
        let mut api = AgentApi::new(None, "stable", AgentPermissions::default());
        assert!(!api.search("crabby").unwrap().is_empty());
        assert!(api
            .install("com.crabbyfiles.files", ARTIFACT, true, 100)
            .is_err());
        assert!(api.uninstall("com.crabbyfiles.files", true, 101).is_err());
        assert_eq!(api.audit().len(), 2);
    }

    #[test]
    fn verified_install_flow_and_rollback_refusal() {
        let dir =
            std::env::temp_dir().join(format!("crabby-store-agent-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let pubkey = foundation::verify::ed25519_public_key(&SEED);
        let perms = AgentPermissions {
            can_read: true,
            can_control: true,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(Some(pubkey), "stable", perms);
        // Install before any manifest: refused.
        assert!(api
            .install("com.crabbyfiles.files", ARTIFACT, true, 200)
            .is_err());
        // Wrong channel: refused.
        let beta = manifest_file(&dir, "2026-12-15T00:00:00Z", "beta");
        assert!(api.load_manifest(&beta, true, 201).is_err());
        let good = manifest_file(&dir, "2026-12-16T00:00:00Z", "stable");
        assert!(api.load_manifest(&good, false, 202).is_err());
        api.load_manifest(&good, true, 203).unwrap();
        // Tampered artifact: refused, state unchanged.
        assert!(api
            .install(
                "com.crabbyfiles.files",
                b"tampered-artifact-bytes!!!!!!",
                true,
                204
            )
            .is_err());
        assert_eq!(
            api.store.state("com.crabbyfiles.files"),
            InstallState::NotInstalled
        );
        // Verified artifact: installs.
        let state = api
            .install("com.crabbyfiles.files", ARTIFACT, true, 205)
            .unwrap();
        assert_eq!(
            state.installed_version().map(|v| v.to_string()),
            Some("0.1.4".into())
        );
        // Same version again: refused (no reinstall/downgrade).
        assert!(api
            .install("com.crabbyfiles.files", ARTIFACT, true, 206)
            .is_err());
        // Older manifest replay: refused.
        let old = manifest_file(&dir, "2026-12-15T00:00:00Z", "stable");
        assert!(api.load_manifest(&old, true, 207).is_err());
        // Uninstall needs confirmation.
        assert!(api.uninstall("com.crabbyfiles.files", false, 208).is_err());
        api.uninstall("com.crabbyfiles.files", true, 209).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
