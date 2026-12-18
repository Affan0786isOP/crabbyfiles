//! Exposure analysis: which inbound services are actually reachable,
//! from how wide a source scope, on which profile — and what a
//! hardening plan would change.
//!
//! This complements [`crate::analysis`] (duplicate/shadow/conflict
//! detection and first-match evaluation). Exposure here is about
//! *effective* reachability: a scary-looking allow rule that is fully
//! shadowed by an earlier block is reported as not effective, and a
//! harmless-looking wide range that happens to include a sensitive
//! service is called out by name.
//!
//! Pure analysis only. Nothing here touches the OS firewall; a
//! hardening step is a reviewed intention that still has to go
//! through the privileged, confirmation-gated plan/execute path in
//! the crate root. When the backend is unavailable or its enabled
//! state is unknown, findings say so instead of assuming protection.
//!
//! Hostile-input posture: rule lists are capped, names are cleaned
//! before rendering, CIDR parsing is strict, and scores saturate.

use std::net::IpAddr;

use crate::analysis::rule_covers;
use crate::{Action, Backend, Direction, FirewallStatus, Profile, Protocol, Rule};

pub const MAX_RULES: usize = 8192;
pub const MAX_FINDINGS: usize = 1024;
pub const MAX_NAME_CHARS: usize = 120;

/// A well-known service whose exposure deserves a named finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SensitiveService {
    pub port: u16,
    pub protocol: Protocol,
    pub name: &'static str,
    /// 1 (note) ..= 5 (critical if world-reachable).
    pub base_severity: u8,
    pub why: &'static str,
}

/// Curated sensitive-service catalog. Deliberately conservative:
/// ordinary web ports (80/443) are absent because publishing them is
/// usually intentional; remote-admin, database and file-sharing
/// ports are present because publishing them rarely is.
pub const SENSITIVE_SERVICES: &[SensitiveService] = &[
    SensitiveService {
        port: 22,
        protocol: Protocol::Tcp,
        name: "SSH",
        base_severity: 4,
        why: "remote shell; brute-force and key attacks",
    },
    SensitiveService {
        port: 23,
        protocol: Protocol::Tcp,
        name: "Telnet",
        base_severity: 5,
        why: "cleartext remote shell",
    },
    SensitiveService {
        port: 445,
        protocol: Protocol::Tcp,
        name: "SMB",
        base_severity: 5,
        why: "file sharing; wormable historically",
    },
    SensitiveService {
        port: 3389,
        protocol: Protocol::Tcp,
        name: "Remote Desktop",
        base_severity: 5,
        why: "remote desktop; credential attacks",
    },
    SensitiveService {
        port: 5900,
        protocol: Protocol::Tcp,
        name: "VNC",
        base_severity: 4,
        why: "remote desktop, often weak auth",
    },
    SensitiveService {
        port: 3306,
        protocol: Protocol::Tcp,
        name: "MySQL",
        base_severity: 5,
        why: "database should not be network-public",
    },
    SensitiveService {
        port: 5432,
        protocol: Protocol::Tcp,
        name: "PostgreSQL",
        base_severity: 5,
        why: "database should not be network-public",
    },
    SensitiveService {
        port: 1433,
        protocol: Protocol::Tcp,
        name: "SQL Server",
        base_severity: 5,
        why: "database should not be network-public",
    },
    SensitiveService {
        port: 6379,
        protocol: Protocol::Tcp,
        name: "Redis",
        base_severity: 5,
        why: "often unauthenticated by default",
    },
    SensitiveService {
        port: 27017,
        protocol: Protocol::Tcp,
        name: "MongoDB",
        base_severity: 5,
        why: "database should not be network-public",
    },
    SensitiveService {
        port: 9200,
        protocol: Protocol::Tcp,
        name: "Elasticsearch",
        base_severity: 4,
        why: "data store with a history of open instances",
    },
    SensitiveService {
        port: 2375,
        protocol: Protocol::Tcp,
        name: "Docker API",
        base_severity: 5,
        why: "unauthenticated container control is host control",
    },
    SensitiveService {
        port: 2379,
        protocol: Protocol::Tcp,
        name: "etcd",
        base_severity: 5,
        why: "cluster state store",
    },
    SensitiveService {
        port: 2049,
        protocol: Protocol::Tcp,
        name: "NFS",
        base_severity: 4,
        why: "file sharing with weak host-based auth",
    },
    SensitiveService {
        port: 111,
        protocol: Protocol::Tcp,
        name: "rpcbind",
        base_severity: 3,
        why: "RPC service mapper",
    },
    SensitiveService {
        port: 161,
        protocol: Protocol::Udp,
        name: "SNMP",
        base_severity: 3,
        why: "device management, community strings",
    },
    SensitiveService {
        port: 53,
        protocol: Protocol::Udp,
        name: "DNS",
        base_severity: 2,
        why: "open resolver can be abused for amplification",
    },
    SensitiveService {
        port: 123,
        protocol: Protocol::Udp,
        name: "NTP",
        base_severity: 2,
        why: "amplification abuse if misconfigured",
    },
    SensitiveService {
        port: 25,
        protocol: Protocol::Tcp,
        name: "SMTP",
        base_severity: 2,
        why: "open relay / spam abuse risk",
    },
    SensitiveService {
        port: 8080,
        protocol: Protocol::Tcp,
        name: "HTTP-alt admin",
        base_severity: 2,
        why: "often an admin console rather than a public site",
    },
    SensitiveService {
        port: 9000,
        protocol: Protocol::Tcp,
        name: "dev/admin service",
        base_severity: 2,
        why: "common development/admin port",
    },
    SensitiveService {
        port: 11211,
        protocol: Protocol::Tcp,
        name: "Memcached",
        base_severity: 4,
        why: "cache with amplification history",
    },
    SensitiveService {
        port: 873,
        protocol: Protocol::Tcp,
        name: "rsync",
        base_severity: 3,
        why: "file sync daemon",
    },
    SensitiveService {
        port: 389,
        protocol: Protocol::Tcp,
        name: "LDAP",
        base_severity: 3,
        why: "directory service",
    },
    SensitiveService {
        port: 5985,
        protocol: Protocol::Tcp,
        name: "WinRM",
        base_severity: 4,
        why: "remote management",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Low,
    Medium,
    High,
    Critical,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
            Severity::Critical => "critical",
        }
    }
    fn from_base(base: u8) -> Severity {
        match base {
            5 => Severity::Critical,
            4 => Severity::High,
            3 => Severity::Medium,
            2 => Severity::Low,
            _ => Severity::Info,
        }
    }
    fn escalate(self) -> Severity {
        match self {
            Severity::Info => Severity::Low,
            Severity::Low => Severity::Medium,
            Severity::Medium => Severity::High,
            Severity::High => Severity::Critical,
            Severity::Critical => Severity::Critical,
        }
    }
    fn deescalate(self) -> Severity {
        match self {
            Severity::Critical => Severity::High,
            Severity::High => Severity::Medium,
            Severity::Medium => Severity::Low,
            Severity::Low => Severity::Info,
            Severity::Info => Severity::Info,
        }
    }
    fn weight(self) -> u32 {
        match self {
            Severity::Info => 1,
            Severity::Low => 4,
            Severity::Medium => 10,
            Severity::High => 25,
            Severity::Critical => 50,
        }
    }
}

/// How wide a rule's remote scope is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteScope {
    /// No remote restriction: every source.
    Anywhere,
    /// A very large network (v4 prefix <= 8, v6 prefix <= 32).
    BroadNetwork,
    /// RFC1918 / ULA private space.
    PrivateNetwork,
    /// Loopback only.
    Loopback,
    /// A specific host or small network.
    Specific,
    /// Unparseable remote value: treated as unknown, never as safe.
    Unparseable,
}

impl RemoteScope {
    pub fn label(self) -> &'static str {
        match self {
            RemoteScope::Anywhere => "any source",
            RemoteScope::BroadNetwork => "broad network",
            RemoteScope::PrivateNetwork => "private network",
            RemoteScope::Loopback => "loopback only",
            RemoteScope::Specific => "specific source",
            RemoteScope::Unparseable => "unparseable source",
        }
    }
}

/// Classify a rule's `remote` value. Strict parsing: junk is
/// [`RemoteScope::Unparseable`], which findings treat as a problem,
/// not as a restriction.
pub fn classify_remote(remote: Option<&str>) -> RemoteScope {
    let Some(raw) = remote else {
        return RemoteScope::Anywhere;
    };
    let raw = raw.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("any") || raw == "0.0.0.0/0" || raw == "::/0" {
        return RemoteScope::Anywhere;
    }
    let (addr, prefix) = match raw.split_once('/') {
        Some((a, p)) => {
            let Ok(prefix) = p.trim().parse::<u32>() else {
                return RemoteScope::Unparseable;
            };
            (a.trim(), Some(prefix))
        }
        None => (raw, None),
    };
    let Ok(ip) = addr.parse::<IpAddr>() else {
        return RemoteScope::Unparseable;
    };
    let max_prefix = if ip.is_ipv4() { 32 } else { 128 };
    let prefix = prefix.unwrap_or(max_prefix);
    if prefix > max_prefix {
        return RemoteScope::Unparseable;
    }
    if ip.is_loopback() {
        return RemoteScope::Loopback;
    }
    let private = match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            // ULA fc00::/7 and link-local fe80::/10.
            let seg = v6.segments()[0];
            (seg & 0xfe00) == 0xfc00 || (seg & 0xffc0) == 0xfe80
        }
    };
    if prefix == 0 {
        return RemoteScope::Anywhere;
    }
    let broad = if ip.is_ipv4() {
        prefix <= 8
    } else {
        prefix <= 32
    };
    if broad && !private {
        return RemoteScope::BroadNetwork;
    }
    if private {
        return RemoteScope::PrivateNetwork;
    }
    RemoteScope::Specific
}

fn clean_name(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExposureKind {
    SensitiveService,
    WidePortRange,
    AppAllowAnywhere,
    UnrestrictedInboundAllow,
    DefaultInboundAllow,
    FirewallDisabled,
    FirewallStateUnknown,
    BackendUnavailable,
    UnparseableRemote,
    OutboundAllowAnywhere,
}

impl ExposureKind {
    pub fn label(self) -> &'static str {
        match self {
            ExposureKind::SensitiveService => "sensitive service exposed",
            ExposureKind::WidePortRange => "wide port range open",
            ExposureKind::AppAllowAnywhere => "application allowed from anywhere",
            ExposureKind::UnrestrictedInboundAllow => "unrestricted inbound allow",
            ExposureKind::DefaultInboundAllow => "default inbound policy allows",
            ExposureKind::FirewallDisabled => "firewall disabled",
            ExposureKind::FirewallStateUnknown => "firewall state unknown",
            ExposureKind::BackendUnavailable => "firewall backend unavailable",
            ExposureKind::UnparseableRemote => "unparseable remote scope",
            ExposureKind::OutboundAllowAnywhere => "outbound allowed anywhere",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExposureFinding {
    pub kind: ExposureKind,
    pub severity: Severity,
    /// Index into the analysed rule list, when rule-scoped.
    pub rule_index: Option<usize>,
    pub rule_id: String,
    pub rule_name: String,
    pub service: Option<&'static str>,
    pub port: Option<u16>,
    pub scope: RemoteScope,
    /// False when an earlier terminal rule fully covers this one, so
    /// the exposure does not actually take effect (first match wins).
    pub effective: bool,
    pub detail: String,
    pub remediation: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExposureReport {
    pub findings: Vec<ExposureFinding>,
    /// 0 (nothing exposed) ..= 100 (wide open). Effective findings
    /// only; shadowed exposures do not inflate the score.
    pub score: u8,
    pub grade: &'static str,
    pub effective_findings: usize,
    pub shadowed_findings: usize,
    pub truncated_rules: usize,
    pub truncated_findings: usize,
    /// Deduped, severity-ordered remediation steps.
    pub top_remediations: Vec<String>,
    pub summary: String,
}

fn protocol_includes(rule: Protocol, service: Protocol) -> bool {
    match rule {
        Protocol::Any => true,
        Protocol::TcpUdp => matches!(service, Protocol::Tcp | Protocol::Udp),
        p => p == service,
    }
}

/// True when rule `index` can never take effect because an earlier
/// enabled terminal rule fully covers it.
pub fn is_shadowed(rules: &[Rule], index: usize) -> bool {
    let Some(rule) = rules.get(index) else {
        return false;
    };
    if !rule.enabled {
        return false;
    }
    rules.iter().take(index).any(|earlier| {
        earlier.enabled && earlier.action != Action::Log && rule_covers(earlier, rule)
    })
}

fn adjust_for_scope_and_profile(
    base: Severity,
    scope: RemoteScope,
    profile: Profile,
    action: Action,
) -> Severity {
    let mut sev = base;
    match scope {
        RemoteScope::Anywhere => {}
        RemoteScope::BroadNetwork => sev = sev.deescalate(),
        RemoteScope::PrivateNetwork => {
            sev = sev.deescalate().deescalate();
        }
        RemoteScope::Specific => {
            sev = sev.deescalate().deescalate().deescalate();
        }
        RemoteScope::Loopback => sev = Severity::Info,
        RemoteScope::Unparseable => sev = sev.escalate(),
    }
    if matches!(profile, Profile::Public | Profile::All) && scope == RemoteScope::Anywhere {
        sev = sev.escalate();
    }
    if action == Action::Limit {
        // Rate limiting blunts brute force but does not remove reach.
        sev = sev.deescalate();
    }
    sev
}

/// Analyse effective exposure of a rule list plus backend status.
/// `status` may be `None` when only a rule list is known; backend
/// findings are then skipped rather than invented.
pub fn analyze_exposure(rules: &[Rule], status: Option<&FirewallStatus>) -> ExposureReport {
    let truncated_rules = rules.len().saturating_sub(MAX_RULES);
    let rules = &rules[..rules.len().min(MAX_RULES)];
    let mut findings: Vec<ExposureFinding> = Vec::new();

    if let Some(status) = status {
        if status.backend == Backend::None || !status.available {
            findings.push(ExposureFinding {
                kind: ExposureKind::BackendUnavailable,
                severity: Severity::High,
                rule_index: None,
                rule_id: String::new(),
                rule_name: String::new(),
                service: None,
                port: None,
                scope: RemoteScope::Anywhere,
                effective: true,
                detail: format!(
                    "no readable firewall backend ({}): {}",
                    status.backend.label(),
                    clean_name(&status.detail)
                ),
                remediation: "install/enable a firewall backend and re-scan; absence of rules is not evidence of protection".into(),
            });
        } else {
            match status.enabled {
                Some(false) => findings.push(ExposureFinding {
                    kind: ExposureKind::FirewallDisabled,
                    severity: Severity::Critical,
                    rule_index: None,
                    rule_id: String::new(),
                    rule_name: String::new(),
                    service: None,
                    port: None,
                    scope: RemoteScope::Anywhere,
                    effective: true,
                    detail:
                        "firewall backend reports itself disabled; rules do not protect anything"
                            .into(),
                    remediation: "enable the firewall before relying on any rule below".into(),
                }),
                None => findings.push(ExposureFinding {
                    kind: ExposureKind::FirewallStateUnknown,
                    severity: Severity::Medium,
                    rule_index: None,
                    rule_id: String::new(),
                    rule_name: String::new(),
                    service: None,
                    port: None,
                    scope: RemoteScope::Anywhere,
                    effective: true,
                    detail: "backend did not report whether it is enabled; protection is unproven"
                        .into(),
                    remediation: "verify the firewall is enabled with the OS tooling".into(),
                }),
                Some(true) => {}
            }
            if status.default_inbound == Some(Action::Allow) {
                findings.push(ExposureFinding {
                    kind: ExposureKind::DefaultInboundAllow,
                    severity: Severity::Critical,
                    rule_index: None,
                    rule_id: String::new(),
                    rule_name: String::new(),
                    service: None,
                    port: None,
                    scope: RemoteScope::Anywhere,
                    effective: true,
                    detail: "default inbound policy is Allow; anything not explicitly blocked is reachable".into(),
                    remediation: "set the default inbound policy to Block and allow services explicitly".into(),
                });
            }
        }
    }

    for (index, rule) in rules.iter().enumerate() {
        if !rule.enabled || rule.action == Action::Block || rule.action == Action::Log {
            continue;
        }
        let scope = classify_remote(rule.remote.as_deref());
        let effective = !is_shadowed(rules, index);
        let name = clean_name(&rule.name);
        let id = clean_name(&rule.id);

        if scope == RemoteScope::Unparseable {
            findings.push(ExposureFinding {
                kind: ExposureKind::UnparseableRemote,
                severity: Severity::Medium,
                rule_index: Some(index),
                rule_id: id.clone(),
                rule_name: name.clone(),
                service: None,
                port: None,
                scope,
                effective,
                detail: format!(
                    "rule '{name}' has an unparseable remote scope; it cannot be treated as restricted"
                ),
                remediation: "fix the remote address/CIDR or remove the rule".into(),
            });
        }

        match rule.direction {
            Direction::Inbound => {
                if let Some((lo, hi)) = rule.ports {
                    let width = u32::from(hi) - u32::from(lo) + 1;
                    for svc in SENSITIVE_SERVICES {
                        if lo <= svc.port
                            && svc.port <= hi
                            && protocol_includes(rule.protocol, svc.protocol)
                        {
                            let severity = adjust_for_scope_and_profile(
                                Severity::from_base(svc.base_severity),
                                scope,
                                rule.profile,
                                rule.action,
                            );
                            findings.push(ExposureFinding {
                                kind: ExposureKind::SensitiveService,
                                severity,
                                rule_index: Some(index),
                                rule_id: id.clone(),
                                rule_name: name.clone(),
                                service: Some(svc.name),
                                port: Some(svc.port),
                                scope,
                                effective,
                                detail: format!(
                                    "{} (port {}/{}) reachable from {} on {} profile via rule '{name}': {}",
                                    svc.name,
                                    svc.port,
                                    svc.protocol.label(),
                                    scope.label(),
                                    rule.profile.label(),
                                    svc.why,
                                ),
                                remediation: format!(
                                    "restrict {} to specific sources or a private network, or remove the allow",
                                    svc.name
                                ),
                            });
                        }
                    }
                    if width >= 1000 && scope == RemoteScope::Anywhere {
                        findings.push(ExposureFinding {
                            kind: ExposureKind::WidePortRange,
                            severity: if width >= 10_000 {
                                Severity::High
                            } else {
                                Severity::Medium
                            },
                            rule_index: Some(index),
                            rule_id: id.clone(),
                            rule_name: name.clone(),
                            service: None,
                            port: None,
                            scope,
                            effective,
                            detail: format!(
                                "rule '{name}' opens {width} ports ({lo}-{hi}) to any source"
                            ),
                            remediation: "narrow the range to the ports actually served".into(),
                        });
                    }
                    if rule.ports == Some((1, 65535)) && scope == RemoteScope::Anywhere {
                        findings.push(ExposureFinding {
                            kind: ExposureKind::UnrestrictedInboundAllow,
                            severity: Severity::Critical,
                            rule_index: Some(index),
                            rule_id: id.clone(),
                            rule_name: name.clone(),
                            service: None,
                            port: None,
                            scope,
                            effective,
                            detail: format!(
                                "rule '{name}' allows every inbound port from any source"
                            ),
                            remediation: "remove the blanket allow; allow named services only"
                                .into(),
                        });
                    }
                } else if rule.app.is_some() && scope == RemoteScope::Anywhere {
                    findings.push(ExposureFinding {
                        kind: ExposureKind::AppAllowAnywhere,
                        severity: Severity::Medium,
                        rule_index: Some(index),
                        rule_id: id.clone(),
                        rule_name: name.clone(),
                        service: None,
                        port: None,
                        scope,
                        effective,
                        detail: format!(
                            "application rule '{name}' allows inbound connections from any source on any port the app opens"
                        ),
                        remediation: "scope the app rule to the profile/network it actually needs".into(),
                    });
                } else if rule.app.is_none() && scope == RemoteScope::Anywhere {
                    findings.push(ExposureFinding {
                        kind: ExposureKind::UnrestrictedInboundAllow,
                        severity: Severity::Critical,
                        rule_index: Some(index),
                        rule_id: id.clone(),
                        rule_name: name.clone(),
                        service: None,
                        port: None,
                        scope,
                        effective,
                        detail: format!(
                            "rule '{name}' allows inbound traffic with no port, app or source restriction"
                        ),
                        remediation: "remove the blanket allow; allow named services only".into(),
                    });
                }
            }
            Direction::Outbound => {
                if rule.ports.is_none() && rule.app.is_none() && scope == RemoteScope::Anywhere {
                    findings.push(ExposureFinding {
                        kind: ExposureKind::OutboundAllowAnywhere,
                        severity: Severity::Info,
                        rule_index: Some(index),
                        rule_id: id.clone(),
                        rule_name: name.clone(),
                        service: None,
                        port: None,
                        scope,
                        effective,
                        detail: format!(
                            "rule '{name}' allows all outbound traffic (common default; noted for completeness)"
                        ),
                        remediation: "no action unless egress filtering is a goal".into(),
                    });
                }
            }
            Direction::Forward => {}
        }
    }

    findings.sort_by(|a, b| {
        b.effective
            .cmp(&a.effective)
            .then(b.severity.cmp(&a.severity))
            .then(a.rule_index.cmp(&b.rule_index))
            .then(a.port.cmp(&b.port))
    });
    let truncated_findings = findings.len().saturating_sub(MAX_FINDINGS);
    findings.truncate(MAX_FINDINGS);

    let effective_findings = findings.iter().filter(|f| f.effective).count();
    let shadowed_findings = findings.len() - effective_findings;
    let raw_score: u32 = findings
        .iter()
        .filter(|f| f.effective)
        .map(|f| f.severity.weight())
        .sum();
    let score = raw_score.min(100) as u8;
    let grade = match score {
        0 => "minimal exposure",
        1..=9 => "low exposure",
        10..=29 => "moderate exposure",
        30..=59 => "high exposure",
        _ => "critical exposure",
    };

    let mut top_remediations: Vec<String> = Vec::new();
    for f in findings.iter().filter(|f| f.effective) {
        if top_remediations.len() >= 8 {
            break;
        }
        if !top_remediations.contains(&f.remediation) {
            top_remediations.push(f.remediation.clone());
        }
    }

    let summary = format!(
        "{grade} (score {score}/100): {effective_findings} effective finding(s), \
         {shadowed_findings} shadowed (not effective){}",
        if truncated_rules > 0 {
            format!(", {truncated_rules} rule(s) beyond cap not analysed")
        } else {
            String::new()
        },
    );

    ExposureReport {
        findings,
        score,
        grade,
        effective_findings,
        shadowed_findings,
        truncated_rules,
        truncated_findings,
        top_remediations,
        summary,
    }
}

/// What changes if one rule were disabled? Recomputes exposure with
/// the rule disabled (locally, in memory) and diffs the scores.
/// This is how a user learns that disabling one of two overlapping
/// allows changes nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct WhatIfDisable {
    pub rule_index: usize,
    pub score_before: u8,
    pub score_after: u8,
    /// Effective findings that would disappear.
    pub findings_removed: usize,
    /// True when other rules keep the same exposure alive.
    pub exposure_remains: bool,
    pub note: String,
}

pub fn what_if_disable(rules: &[Rule], index: usize) -> Option<WhatIfDisable> {
    if index >= rules.len() || index >= MAX_RULES {
        return None;
    }
    let before = analyze_exposure(rules, None);
    let mut modified: Vec<Rule> = rules.iter().take(MAX_RULES).cloned().collect();
    modified[index].enabled = false;
    let after = analyze_exposure(&modified, None);
    let removed = before
        .effective_findings
        .saturating_sub(after.effective_findings);
    let remains = after.score > 0 && after.score >= before.score;
    Some(WhatIfDisable {
        rule_index: index,
        score_before: before.score,
        score_after: after.score,
        findings_removed: removed,
        exposure_remains: remains,
        note: if before.score == after.score && before.score > 0 {
            "disabling this rule alone does not reduce exposure; another rule keeps it open".into()
        } else if after.score == 0 {
            "disabling this rule removes all analysed exposure".into()
        } else {
            "disabling this rule reduces but does not eliminate exposure".into()
        },
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardeningAction {
    DisableRule,
    RestrictRemote,
    RestrictProfile,
    NarrowPortRange,
    EnableFirewall,
    SetDefaultInboundBlock,
    ReviewManually,
}

impl HardeningAction {
    pub fn label(self) -> &'static str {
        match self {
            HardeningAction::DisableRule => "disable rule",
            HardeningAction::RestrictRemote => "restrict source scope",
            HardeningAction::RestrictProfile => "restrict to home/private profile",
            HardeningAction::NarrowPortRange => "narrow port range",
            HardeningAction::EnableFirewall => "enable firewall",
            HardeningAction::SetDefaultInboundBlock => "set default inbound to block",
            HardeningAction::ReviewManually => "review manually",
        }
    }
}

/// One planned hardening step. Planning only: `executes` is always
/// false here; applying goes through the gated plan/execute path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardeningStep {
    pub action: HardeningAction,
    pub rule_id: String,
    pub rationale: String,
    pub severity: Severity,
    pub requires_confirmation: bool,
    pub executes: bool,
}

/// Build an ordered hardening plan for effective findings at or above
/// `min_severity`. Shadowed findings are skipped: fixing a rule that
/// never applies is theatre.
pub fn plan_hardening(report: &ExposureReport, min_severity: Severity) -> Vec<HardeningStep> {
    let mut steps: Vec<HardeningStep> = Vec::new();
    for f in &report.findings {
        if !f.effective || f.severity < min_severity {
            continue;
        }
        let action = match f.kind {
            ExposureKind::FirewallDisabled | ExposureKind::BackendUnavailable => {
                HardeningAction::EnableFirewall
            }
            ExposureKind::DefaultInboundAllow => HardeningAction::SetDefaultInboundBlock,
            ExposureKind::UnrestrictedInboundAllow => HardeningAction::DisableRule,
            ExposureKind::WidePortRange => HardeningAction::NarrowPortRange,
            ExposureKind::SensitiveService => {
                if f.scope == RemoteScope::Anywhere {
                    HardeningAction::RestrictRemote
                } else {
                    HardeningAction::ReviewManually
                }
            }
            ExposureKind::AppAllowAnywhere => HardeningAction::RestrictProfile,
            ExposureKind::UnparseableRemote => HardeningAction::ReviewManually,
            ExposureKind::FirewallStateUnknown => HardeningAction::ReviewManually,
            ExposureKind::OutboundAllowAnywhere => continue,
        };
        let step = HardeningStep {
            action,
            rule_id: f.rule_id.clone(),
            rationale: format!("{}: {}", f.kind.label(), f.remediation),
            severity: f.severity,
            requires_confirmation: true,
            executes: false,
        };
        // One step per (action, rule): a wide range hitting five
        // services is one narrowing job, not five.
        if !steps
            .iter()
            .any(|s| s.action == step.action && s.rule_id == step.rule_id)
        {
            steps.push(step);
        }
        if steps.len() >= 256 {
            break;
        }
    }
    steps
}

/// Bounded plain-text rendering for logs/agent replies.
pub fn render_report(report: &ExposureReport, max_lines: usize) -> String {
    let cap = max_lines.clamp(1, 512);
    let mut lines = vec![report.summary.clone()];
    for f in &report.findings {
        if lines.len() >= cap {
            lines.push(format!(
                "... {} more finding(s) not shown",
                report.findings.len() + 1 - lines.len()
            ));
            break;
        }
        lines.push(format!(
            "[{}] {}{} {}",
            f.severity.label(),
            f.kind.label(),
            if f.effective { "" } else { " (shadowed)" },
            f.detail
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Backend;

    fn rule(
        name: &str,
        action: Action,
        direction: Direction,
        protocol: Protocol,
        ports: Option<(u16, u16)>,
        remote: Option<&str>,
        profile: Profile,
    ) -> Rule {
        Rule {
            id: format!("test:{name}"),
            name: name.into(),
            enabled: true,
            action,
            direction,
            protocol,
            ports,
            app: None,
            remote: remote.map(str::to_string),
            profile,
            backend: Backend::Ufw,
            handle: None,
            number: None,
            raw: String::new(),
        }
    }

    fn allow_ssh(remote: Option<&str>, profile: Profile) -> Rule {
        rule(
            "ssh",
            Action::Allow,
            Direction::Inbound,
            Protocol::Tcp,
            Some((22, 22)),
            remote,
            profile,
        )
    }

    fn status(enabled: Option<bool>, default_inbound: Option<Action>) -> FirewallStatus {
        FirewallStatus {
            backend: Backend::Ufw,
            available: true,
            enabled,
            profile: Profile::Home,
            default_inbound,
            default_outbound: Some(Action::Allow),
            detail: "ok".into(),
            privileged: false,
        }
    }

    #[test]
    fn classify_remote_scopes() {
        assert_eq!(classify_remote(None), RemoteScope::Anywhere);
        assert_eq!(classify_remote(Some("0.0.0.0/0")), RemoteScope::Anywhere);
        assert_eq!(classify_remote(Some("any")), RemoteScope::Anywhere);
        assert_eq!(
            classify_remote(Some("10.0.0.0/8")),
            RemoteScope::PrivateNetwork
        );
        assert_eq!(
            classify_remote(Some("192.168.1.0/24")),
            RemoteScope::PrivateNetwork
        );
        assert_eq!(classify_remote(Some("127.0.0.1")), RemoteScope::Loopback);
        assert_eq!(classify_remote(Some("203.0.113.7")), RemoteScope::Specific);
        assert_eq!(
            classify_remote(Some("198.51.100.0/8")),
            RemoteScope::BroadNetwork
        );
        assert_eq!(
            classify_remote(Some("fd00::/8")),
            RemoteScope::PrivateNetwork
        );
        assert_eq!(classify_remote(Some("not-an-ip")), RemoteScope::Unparseable);
        assert_eq!(
            classify_remote(Some("10.0.0.0/99")),
            RemoteScope::Unparseable
        );
        assert_eq!(
            classify_remote(Some("10.0.0.0/x")),
            RemoteScope::Unparseable
        );
    }

    #[test]
    fn ssh_anywhere_public_is_critical() {
        let report = analyze_exposure(&[allow_ssh(None, Profile::Public)], None);
        assert_eq!(report.effective_findings, 1);
        assert_eq!(report.findings[0].severity, Severity::Critical);
        assert_eq!(report.findings[0].service, Some("SSH"));
    }

    #[test]
    fn ssh_private_home_is_low() {
        let report = analyze_exposure(&[allow_ssh(Some("192.168.1.0/24"), Profile::Home)], None);
        assert!(report.findings[0].severity <= Severity::Low);
    }

    #[test]
    fn ssh_loopback_is_info() {
        let report = analyze_exposure(&[allow_ssh(Some("127.0.0.1"), Profile::All)], None);
        assert_eq!(report.findings[0].severity, Severity::Info);
    }

    #[test]
    fn limit_deescalates() {
        let mut r = allow_ssh(None, Profile::Home);
        r.action = Action::Limit;
        let report = analyze_exposure(&[r], None);
        assert_eq!(report.findings[0].severity, Severity::Medium);
    }

    #[test]
    fn shadowed_allow_not_effective() {
        let block = rule(
            "block-ssh",
            Action::Block,
            Direction::Inbound,
            Protocol::Tcp,
            Some((22, 22)),
            None,
            Profile::All,
        );
        let report = analyze_exposure(&[block, allow_ssh(None, Profile::All)], None);
        assert_eq!(report.shadowed_findings, 1);
        assert_eq!(report.score, 0);
    }

    #[test]
    fn wide_range_names_services_inside() {
        let wide = rule(
            "wide",
            Action::Allow,
            Direction::Inbound,
            Protocol::Tcp,
            Some((1, 10000)),
            None,
            Profile::All,
        );
        let report = analyze_exposure(&[wide], None);
        assert!(report
            .findings
            .iter()
            .any(|f| f.kind == ExposureKind::WidePortRange));
        assert!(report.findings.iter().any(|f| f.service == Some("SMB")));
        assert_eq!(report.score, 100);
    }

    #[test]
    fn disabled_firewall_and_default_allow() {
        let report = analyze_exposure(&[], Some(&status(Some(false), Some(Action::Allow))));
        assert!(report
            .findings
            .iter()
            .any(|f| f.kind == ExposureKind::FirewallDisabled));
        assert!(report
            .findings
            .iter()
            .any(|f| f.kind == ExposureKind::DefaultInboundAllow));
    }

    #[test]
    fn unknown_state_is_not_assumed_safe() {
        let report = analyze_exposure(&[], Some(&status(None, Some(Action::Block))));
        assert!(report
            .findings
            .iter()
            .any(|f| f.kind == ExposureKind::FirewallStateUnknown));
    }

    #[test]
    fn unavailable_backend_reported() {
        let mut s = status(None, None);
        s.backend = Backend::None;
        s.available = false;
        let report = analyze_exposure(&[], Some(&s));
        assert!(report
            .findings
            .iter()
            .any(|f| f.kind == ExposureKind::BackendUnavailable));
    }

    #[test]
    fn what_if_disable_overlapping_allows() {
        let rules = vec![allow_ssh(None, Profile::All), allow_ssh(None, Profile::All)];
        let w = what_if_disable(&rules, 0).expect("valid index");
        assert!(w.exposure_remains);
        assert_eq!(w.score_before, w.score_after);
        assert!(what_if_disable(&rules, 99).is_none());
    }

    #[test]
    fn what_if_disable_only_rule_clears() {
        let rules = vec![allow_ssh(None, Profile::Home)];
        let w = what_if_disable(&rules, 0).expect("valid index");
        assert_eq!(w.score_after, 0);
        assert_eq!(w.findings_removed, 1);
    }

    #[test]
    fn hardening_plan_dedupes_and_never_executes() {
        let wide = rule(
            "wide",
            Action::Allow,
            Direction::Inbound,
            Protocol::Tcp,
            Some((1, 10000)),
            None,
            Profile::All,
        );
        let report = analyze_exposure(&[wide], None);
        let plan = plan_hardening(&report, Severity::Medium);
        assert!(plan.iter().all(|s| !s.executes && s.requires_confirmation));
        let narrow = plan
            .iter()
            .filter(|s| s.action == HardeningAction::NarrowPortRange)
            .count();
        assert_eq!(narrow, 1);
    }

    #[test]
    fn unparseable_remote_flagged() {
        let report = analyze_exposure(&[allow_ssh(Some("garbage"), Profile::Home)], None);
        assert!(report
            .findings
            .iter()
            .any(|f| f.kind == ExposureKind::UnparseableRemote));
    }

    #[test]
    fn disabled_rules_ignored() {
        let mut r = allow_ssh(None, Profile::Public);
        r.enabled = false;
        let report = analyze_exposure(&[r], None);
        assert!(report.findings.is_empty());
        assert_eq!(report.score, 0);
    }

    #[test]
    fn udp_service_needs_udp() {
        let dns_tcp = rule(
            "dns",
            Action::Allow,
            Direction::Inbound,
            Protocol::Tcp,
            Some((53, 53)),
            None,
            Profile::All,
        );
        let report = analyze_exposure(&[dns_tcp], None);
        assert!(report.findings.is_empty());
        let mut dns_udp = rule(
            "dns",
            Action::Allow,
            Direction::Inbound,
            Protocol::Udp,
            Some((53, 53)),
            None,
            Profile::All,
        );
        dns_udp.id = "test:dns-udp".into();
        let report = analyze_exposure(&[dns_udp], None);
        assert_eq!(report.findings[0].service, Some("DNS"));
    }

    #[test]
    fn render_bounded_and_clean() {
        let mut r = allow_ssh(None, Profile::Public);
        r.name = "bad\u{7}name".into();
        let report = analyze_exposure(&[r], None);
        let text = render_report(&report, 2);
        assert!(!text.contains('\u{7}'));
        assert!(text.lines().count() <= 3);
    }
}
