//! Security Center depth: extra read-only probes (SSH server
//! config, SSH key permissions, passwordless sudo, writable PATH
//! entries) and durable state (privacy toggles, agent grants,
//! quarantine registry, hash-chained audit log) under a per-user
//! data directory.
//!
//! Same honesty contract as the rest of the crate: a probe that
//! cannot read its evidence says "not verified", never guesses.
//! Parsers are pure functions over config text so they are tested
//! without touching the host. Persistence writes atomically with
//! `0600` permissions on unix; a tampered audit log fails to load
//! loudly instead of being silently reset (resetting it would
//! destroy exactly the evidence the chain exists to preserve).

use std::path::{Path, PathBuf};

use crate::{AgentPolicy, AuditLog, Category, Check, PrivacySettings, QuarantineStore, Status};

// ------------------------------------------------------------ SSH server

fn sshd_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    // sshd_config: first obtained value wins; `Match` blocks end
    // the global section for our purposes. Keywords are
    // case-insensitive and may use `=` or whitespace.
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = match line.split_once(['=', ' ', '\t']) {
            Some((k, v)) => (k, v.trim_start_matches(['=', ' ', '\t'])),
            None => continue,
        };
        if k.eq_ignore_ascii_case("match") {
            break;
        }
        if k.eq_ignore_ascii_case(key) {
            return Some(v.split_whitespace().next().unwrap_or(""));
        }
    }
    None
}

/// Judge an sshd_config's global section. `None` text = file not
/// readable / not present; the caller decides which that was.
pub fn check_from_sshd_config(text: Option<&str>, evidence: &str) -> Check {
    let cat = Category::Account;
    let Some(text) = text else {
        return Check::new(
            "ssh-server", cat, "SSH server", Status::Unknown,
            "No readable SSH server config was found, so remote sign-in settings are not verified. If you do not use SSH, confirm the server is off in system settings.",
            evidence.to_string(),
            Some("If SSH is unused, disable the SSH server; if used, prefer key-only sign-in.".into()),
        );
    };
    let root = sshd_value(text, "PermitRootLogin");
    let password = sshd_value(text, "PasswordAuthentication");
    let empty_pw = sshd_value(text, "PermitEmptyPasswords");
    let root_bad = matches!(root, Some(v) if v.eq_ignore_ascii_case("yes"));
    let empty_bad = matches!(empty_pw, Some(v) if v.eq_ignore_ascii_case("yes"));
    if root_bad || empty_bad {
        let what = if root_bad {
            "direct root sign-in over SSH is allowed"
        } else {
            "SSH allows empty passwords"
        };
        return Check::new(
            "ssh-server", cat, "SSH server", Status::AtRisk,
            format!("The SSH server config says {what}. Anyone who can reach this device can try to sign in as an administrator."),
            evidence.to_string(),
            Some("Set PermitRootLogin to prohibit-password (or no) and PermitEmptyPasswords to no, then restart sshd.".into()),
        );
    }
    match password {
        Some(v) if v.eq_ignore_ascii_case("no") => Check::new(
            "ssh-server", cat, "SSH server", Status::Protected,
            "SSH password sign-in is off (key-based sign-in only) and direct root password sign-in is not allowed. Per-user Match blocks were not evaluated.",
            evidence.to_string(), None,
        ),
        Some(v) if v.eq_ignore_ascii_case("yes") => Check::new(
            "ssh-server", cat, "SSH server", Status::Attention,
            "SSH accepts password sign-in, so the account password is reachable from the network. Key-only sign-in removes password guessing entirely.",
            evidence.to_string(),
            Some("Install an SSH key, then set PasswordAuthentication no.".into()),
        ),
        _ => Check::new(
            "ssh-server", cat, "SSH server", Status::Unknown,
            "The SSH config does not set PasswordAuthentication explicitly; the compiled-in default (usually yes) was not verified, so no claim is made.",
            evidence.to_string(),
            Some("Set PasswordAuthentication explicitly, ideally no with key sign-in.".into()),
        ),
    }
}

// ------------------------------------------------------------ SSH keys

/// Judge `~/.ssh` permissions from observed unix modes.
/// `dir_mode: None` = no `.ssh` directory (nothing to protect).
/// `private_keys` = (file name, mode) for files that look like
/// private keys (not `.pub`, not config/known_hosts).
pub fn check_from_ssh_key_perms(dir_mode: Option<u32>, private_keys: &[(String, u32)]) -> Check {
    let cat = Category::Account;
    let Some(dir_mode) = dir_mode else {
        return Check::new(
            "ssh-keys", cat, "SSH keys", Status::Unknown,
            "No ~/.ssh directory was found, so there are no SSH keys to check. That is fine if you do not use SSH keys.",
            "~/.ssh absent".to_string(), None,
        );
    };
    let loose_dir = dir_mode & 0o077 != 0;
    let loose_keys: Vec<&str> = private_keys
        .iter()
        .filter(|(_, mode)| mode & 0o077 != 0)
        .map(|(name, _)| name.as_str())
        .collect();
    if loose_dir || !loose_keys.is_empty() {
        let mut parts = Vec::new();
        if loose_dir {
            parts.push(format!("~/.ssh itself is mode {:o}", dir_mode & 0o777));
        }
        if !loose_keys.is_empty() {
            parts.push(format!(
                "private key file(s) readable by others: {}",
                loose_keys.join(", ")
            ));
        }
        return Check::new(
            "ssh-keys", cat, "SSH keys", Status::AtRisk,
            format!("SSH key material is exposed to other local users ({}). A copied private key signs in as you wherever it is accepted.", parts.join("; ")),
            "~/.ssh permission bits".to_string(),
            Some("chmod 700 ~/.ssh and chmod 600 on private key files; rotate any key that was exposed.".into()),
        );
    }
    Check::new(
        "ssh-keys", cat, "SSH keys", Status::Protected,
        format!(
            "~/.ssh is private (mode {:o}) and {} private key file(s) are owner-only. Key passphrases were not checked.",
            dir_mode & 0o777,
            private_keys.len()
        ),
        "~/.ssh permission bits".to_string(), None,
    )
}

#[cfg(unix)]
fn probe_ssh_keys() -> Check {
    use std::os::unix::fs::PermissionsExt;
    let Some(home) = std::env::var_os("HOME") else {
        return check_from_ssh_key_perms(None, &[]);
    };
    let dir = PathBuf::from(home).join(".ssh");
    let Ok(meta) = std::fs::metadata(&dir) else {
        return check_from_ssh_key_perms(None, &[]);
    };
    let mut keys = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with(".pub")
                || matches!(
                    name.as_str(),
                    "config" | "known_hosts" | "known_hosts.old" | "authorized_keys"
                )
            {
                continue;
            }
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    keys.push((name, m.permissions().mode()));
                }
            }
        }
    }
    keys.sort();
    check_from_ssh_key_perms(Some(meta.permissions().mode()), &keys)
}

// ------------------------------------------------------------ sudo

/// Judge sudoers text for passwordless grants. Comments and
/// `Defaults` lines are ignored; a `NOPASSWD:` tag anywhere else
/// is a finding. Unreadable sudoers is the common case
/// unprivileged and is reported as not verified by the caller.
pub fn check_from_sudoers(text: &str, evidence: &str) -> Check {
    let cat = Category::Account;
    let mut grants = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("Defaults") {
            continue;
        }
        if line.contains("NOPASSWD:") || line.contains("NOPASSWD :") {
            let who = line.split_whitespace().next().unwrap_or("?");
            grants.push(who.to_string());
        }
    }
    if grants.is_empty() {
        Check::new(
            "sudo-nopasswd", cat, "Passwordless sudo", Status::Protected,
            "No passwordless sudo (NOPASSWD) grants were found in the readable sudoers text. Included files under sudoers.d were checked only when readable.",
            evidence.to_string(), None,
        )
    } else {
        grants.sort();
        grants.dedup();
        Check::new(
            "sudo-nopasswd", cat, "Passwordless sudo", Status::Attention,
            format!(
                "Passwordless sudo is granted to: {}. Any process running as that user can become root without a password prompt.",
                grants.join(", ")
            ),
            evidence.to_string(),
            Some("Remove NOPASSWD unless this is a deliberate, scoped automation grant.".into()),
        )
    }
}

fn probe_sudo() -> Check {
    let mut texts = Vec::new();
    let mut read_any = false;
    if let Ok(t) = std::fs::read_to_string("/etc/sudoers") {
        read_any = true;
        texts.push(t);
    }
    if let Ok(entries) = std::fs::read_dir("/etc/sudoers.d") {
        for e in entries.flatten() {
            if let Ok(t) = std::fs::read_to_string(e.path()) {
                read_any = true;
                texts.push(t);
            }
        }
    }
    if !read_any {
        return Check::new(
            "sudo-nopasswd", Category::Account, "Passwordless sudo", Status::Unknown,
            "sudoers is not readable without administrator rights, so passwordless-sudo grants are not verified.",
            "/etc/sudoers unreadable unprivileged".to_string(),
            Some("Review with sudo visudo / sudo grep -r NOPASSWD /etc/sudoers /etc/sudoers.d.".into()),
        );
    }
    check_from_sudoers(&texts.join("\n"), "/etc/sudoers (+ readable sudoers.d)")
}

// ------------------------------------------------------------ PATH

/// Judge PATH entries from observed (entry, mode) pairs; `None`
/// mode = entry does not exist. World-writable or relative/empty
/// entries let another local user plant a command you will run.
pub fn check_from_path_entries(entries: &[(String, Option<u32>)]) -> Check {
    let cat = Category::AppPermissions;
    let mut bad = Vec::new();
    for (entry, mode) in entries {
        if entry.is_empty() || entry == "." {
            bad.push(format!("{entry:?} (current directory)"));
        } else if !entry.starts_with('/') {
            bad.push(format!("{entry} (relative path)"));
        } else if let Some(mode) = mode {
            if mode & 0o002 != 0 {
                bad.push(format!("{entry} (world-writable, mode {:o})", mode & 0o777));
            }
        }
    }
    if bad.is_empty() {
        Check::new(
            "path-writable", cat, "Command search path", Status::Protected,
            format!(
                "All {} PATH entries are absolute and none is world-writable, so other local users cannot plant commands ahead of system ones.",
                entries.len()
            ),
            "PATH entries + directory permission bits".to_string(), None,
        )
    } else {
        Check::new(
            "path-writable", cat, "Command search path", Status::AtRisk,
            format!(
                "Unsafe PATH entr{}: {}. A planted executable there runs with your rights when you type its name.",
                if bad.len() == 1 { "y" } else { "ies" },
                bad.join(", ")
            ),
            "PATH entries + directory permission bits".to_string(),
            Some("Remove relative/current-directory PATH entries and chmod o-w world-writable PATH directories.".into()),
        )
    }
}

#[cfg(unix)]
fn probe_path() -> Check {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var("PATH").unwrap_or_default();
    let entries: Vec<(String, Option<u32>)> = path
        .split(':')
        .map(|e| {
            let mode = std::fs::metadata(e).ok().map(|m| m.permissions().mode());
            (e.to_string(), mode)
        })
        .collect();
    check_from_path_entries(&entries)
}

/// Extra Linux probes. Other platforms keep their existing checks;
/// these concepts (sshd_config, sudoers, unix modes) are not
/// claimed there.
pub fn extra_checks_linux() -> Vec<Check> {
    let sshd = std::fs::read_to_string("/etc/ssh/sshd_config").ok();
    vec![
        check_from_sshd_config(sshd.as_deref(), "/etc/ssh/sshd_config (global section)"),
        #[cfg(unix)]
        probe_ssh_keys(),
        probe_sudo(),
        #[cfg(unix)]
        probe_path(),
    ]
}

// ------------------------------------------------------------ persistence

/// Per-user state directory: `$CRABBY_SECURITY_HOME`, else
/// `$XDG_DATA_HOME/crabby-security`, else
/// `~/.local/share/crabby-security` (unix), `%APPDATA%` (Windows),
/// `~/Library/Application Support` (macOS). `None` when no home
/// can be determined — the app then runs session-only and says so.
pub fn state_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CRABBY_SECURITY_HOME") {
        return Some(PathBuf::from(dir));
    }
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("crabby-security"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/crabby-security"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return Some(PathBuf::from(xdg).join("crabby-security"));
            }
        }
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/crabby-security"))
    }
}

#[derive(Clone, Debug)]
pub struct PersistedState {
    pub privacy: PrivacySettings,
    pub policy: AgentPolicy,
    pub quarantine: QuarantineStore,
    pub audit: AuditLog,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            privacy: PrivacySettings::new(),
            policy: AgentPolicy::new(),
            quarantine: QuarantineStore::new(),
            audit: AuditLog::new(),
        }
    }
}

fn write_atomic_private(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

impl PersistedState {
    /// Load state from `dir`. Missing files = defaults for that
    /// piece. A present-but-corrupt audit/quarantine/policy file
    /// is an error (never silently reset); privacy values are
    /// applied leniently onto defaults (locked toggles win).
    pub fn load(dir: &Path) -> Result<Self, String> {
        let mut state = Self::default();
        if let Ok(text) = std::fs::read_to_string(dir.join("privacy.txt")) {
            state.privacy.apply_serialized(&text);
        }
        if let Ok(text) = std::fs::read_to_string(dir.join("agent-policy.txt")) {
            state.policy = AgentPolicy::parse_serialized(&text)?;
        }
        if let Ok(text) = std::fs::read_to_string(dir.join("quarantine.txt")) {
            state.quarantine = QuarantineStore::parse(&text)?;
        }
        if let Ok(text) = std::fs::read_to_string(dir.join("audit.txt")) {
            // AuditLog::parse verifies the hash chain.
            state.audit = AuditLog::parse(&text)
                .map_err(|e| format!("audit log in {} failed verification: {e}", dir.display()))?;
        }
        Ok(state)
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        write_atomic_private(&dir.join("privacy.txt"), &self.privacy.serialize())?;
        write_atomic_private(&dir.join("agent-policy.txt"), &self.policy.serialize())?;
        write_atomic_private(&dir.join("quarantine.txt"), &self.quarantine.serialize())?;
        write_atomic_private(&dir.join("audit.txt"), &self.audit.serialize())?;
        Ok(())
    }

    /// Where quarantined bytes live: inside the state dir, not a
    /// shared temp folder other users can browse.
    pub fn quarantine_dir(dir: &Path) -> PathBuf {
        dir.join("quarantine")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentScope;

    #[test]
    fn sshd_config_judgements() {
        let hard = "Port 22\nPermitRootLogin prohibit-password\nPasswordAuthentication no\n";
        assert_eq!(
            check_from_sshd_config(Some(hard), "t").status,
            Status::Protected
        );
        let pw = "PasswordAuthentication yes\n";
        assert_eq!(
            check_from_sshd_config(Some(pw), "t").status,
            Status::Attention
        );
        let root = "PermitRootLogin yes\nPasswordAuthentication no\n";
        assert_eq!(
            check_from_sshd_config(Some(root), "t").status,
            Status::AtRisk
        );
        // First value wins; Match blocks are not global settings.
        let tricky = "PasswordAuthentication no\nMatch User bob\n  PasswordAuthentication yes\n";
        assert_eq!(
            check_from_sshd_config(Some(tricky), "t").status,
            Status::Protected
        );
        let unset = "Port 22\n";
        assert_eq!(
            check_from_sshd_config(Some(unset), "t").status,
            Status::Unknown
        );
        assert_eq!(check_from_sshd_config(None, "t").status, Status::Unknown);
    }

    #[test]
    fn ssh_key_and_path_and_sudo_judgements() {
        assert_eq!(
            check_from_ssh_key_perms(Some(0o700), &[("id_ed25519".into(), 0o600)]).status,
            Status::Protected
        );
        assert_eq!(
            check_from_ssh_key_perms(Some(0o755), &[]).status,
            Status::AtRisk
        );
        assert_eq!(
            check_from_ssh_key_perms(Some(0o700), &[("id_rsa".into(), 0o644)]).status,
            Status::AtRisk
        );
        assert_eq!(check_from_ssh_key_perms(None, &[]).status, Status::Unknown);

        let ok = vec![
            ("/usr/bin".to_string(), Some(0o755)),
            ("/home/u/.local/bin".to_string(), Some(0o700)),
        ];
        assert_eq!(check_from_path_entries(&ok).status, Status::Protected);
        for bad in [
            vec![(".".to_string(), Some(0o755))],
            vec![("bin".to_string(), Some(0o755))],
            vec![("/tmp/tools".to_string(), Some(0o777))],
            vec![("".to_string(), None)],
        ] {
            assert_eq!(
                check_from_path_entries(&bad).status,
                Status::AtRisk,
                "{bad:?}"
            );
        }

        assert_eq!(
            check_from_sudoers("root ALL=(ALL) ALL\n%sudo ALL=(ALL) ALL\n", "t").status,
            Status::Protected
        );
        let np = check_from_sudoers("alice ALL=(ALL) NOPASSWD: ALL\n", "t");
        assert_eq!(np.status, Status::Attention);
        assert!(np.detail.contains("alice"));
        // Comments mentioning NOPASSWD are not grants.
        assert_eq!(
            check_from_sudoers("# NOPASSWD: was removed\n", "t").status,
            Status::Protected
        );
    }

    #[test]
    fn persisted_state_roundtrip_and_tamper_refusal() {
        let dir =
            std::env::temp_dir().join(format!("crabby-security-depth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Empty dir = defaults, deny-by-default.
        let state = PersistedState::load(&dir).unwrap();
        assert_eq!(state.policy.granted_count(), 0);

        let mut state = PersistedState::default();
        state.privacy.set("agent-api", true).unwrap();
        state
            .policy
            .set_granted(AgentScope::ReadStatus, true)
            .unwrap();
        state
            .audit
            .append_local("security.test", "target", "detail");
        state.save(&dir).unwrap();

        let loaded = PersistedState::load(&dir).unwrap();
        assert!(loaded.privacy.get("agent-api").unwrap().enabled);
        // Locked promise survives persistence.
        assert!(!loaded.privacy.get("telemetry").unwrap().enabled);
        assert!(loaded.policy.is_granted(AgentScope::ReadStatus));
        assert_eq!(loaded.audit.entries().len(), 1);
        loaded.audit.verify().unwrap();

        // Tampering with the audit file is a load error, not a reset.
        let audit_path = dir.join("audit.txt");
        let text = std::fs::read_to_string(&audit_path).unwrap();
        std::fs::write(&audit_path, text.replace("detail", "forged")).unwrap();
        assert!(PersistedState::load(&dir).is_err());

        // A persisted non-delegable grant is refused on load.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("agent-policy.txt"),
            "# crabby-security agent-policy v1\nsecurity.permissions.change=1\n",
        )
        .unwrap();
        assert!(PersistedState::load(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
