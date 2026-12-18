//! Crabby Firewall core: firewall status + rule model, parsers for the
//! real Linux backends (ufw / nftables / iptables), Windows Defender
//! Firewall via `netsh advfirewall` and macOS Application Firewall /
//! pf via `socketfilterfw` + `pfctl` (see `winmac`; cross-checked and
//! parser-tested, not yet run on real Windows/macOS hardware), gated
//! rule create/delete planning, search, and a semantic agent API
//! (list / get / actions with permissions and an audit log).
//!
//! Safety model, in one paragraph: reading is always allowed and never
//! fabricates state — if a backend binary is missing or the kernel
//! refuses (container without CAP_NET_ADMIN, no root, …) the snapshot
//! says so in plain words. Mutating anything is a two-step dance:
//! [`plan_create`] / [`plan_delete`] first produce a [`PlannedCommand`]
//! (exact argv, shown to the user), and [`execute_plan`] refuses to run
//! it without explicit confirmation. Privilege is never assumed: plans
//! that need root/admin say so, and execution goes through `pkexec`
//! when present instead of silently failing or pretending.
//!
//! No external dependencies; everything here is std + in-tree crates.

use std::collections::BTreeSet;

pub mod analysis;
pub mod bundle;
pub mod exposure;
mod winmac;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
pub use winmac::{
    parse_netsh_profiles, parse_netsh_rules, parse_pfctl_info, parse_socketfilterfw_apps,
    parse_socketfilterfw_state, snapshot_from_macos, snapshot_from_netsh, NetshProfile,
};

// ---------------------------------------------------------------- model

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Backend {
    Ufw,
    Nftables,
    Iptables,
    /// Windows Defender Firewall (netsh advfirewall).
    WindowsDefender,
    /// macOS Application Firewall + pf (socketfilterfw / pfctl).
    MacPf,
    None,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::Ufw => "ufw",
            Backend::Nftables => "nftables",
            Backend::Iptables => "iptables",
            Backend::WindowsDefender => "Windows Defender Firewall",
            Backend::MacPf => "macOS pf",
            Backend::None => "none detected",
        }
    }
    /// True when this build can actually drive the backend on this OS.
    pub fn drivable_here(self) -> bool {
        match self {
            Backend::Ufw | Backend::Nftables | Backend::Iptables => cfg!(target_os = "linux"),
            Backend::WindowsDefender => cfg!(target_os = "windows"),
            Backend::MacPf => cfg!(target_os = "macos"),
            Backend::None => false,
        }
    }
}

/// Network profile. Linux backends have no OS profile concept, so the
/// profile is a Crabby-side preset (default policies + which rules are
/// suggested); Windows maps Home→Private, Public→Public natively.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Profile {
    Home,
    Public,
    All,
}

impl Profile {
    pub fn label(self) -> &'static str {
        match self {
            Profile::Home => "Home",
            Profile::Public => "Public",
            Profile::All => "All profiles",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Profile::Home => "Trusted network: discoverable, file/printer sharing may be allowed",
            Profile::Public => "Untrusted network: inbound blocked by default, no discovery",
            Profile::All => "Applies on every network",
        }
    }
    /// Suggested default inbound policy for the profile.
    pub fn default_inbound(self) -> Action {
        Action::Block
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Inbound,
    Outbound,
    Forward,
}

impl Direction {
    pub fn label(self) -> &'static str {
        match self {
            Direction::Inbound => "Inbound",
            Direction::Outbound => "Outbound",
            Direction::Forward => "Forward",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Allow,
    Block,
    /// ufw LIMIT / nft limit: allow but rate-limit (brute-force guard).
    Limit,
    Log,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Allow => "Allow",
            Action::Block => "Block",
            Action::Limit => "Limit",
            Action::Log => "Log",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    Tcp,
    Udp,
    TcpUdp,
    Icmp,
    Any,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Protocol::Tcp => "TCP",
            Protocol::Udp => "UDP",
            Protocol::TcpUdp => "TCP+UDP",
            Protocol::Icmp => "ICMP",
            Protocol::Any => "Any",
        }
    }
    pub fn parse(s: &str) -> Option<Protocol> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tcp" => Some(Protocol::Tcp),
            "udp" => Some(Protocol::Udp),
            "tcp+udp" | "tcp/udp" | "both" => Some(Protocol::TcpUdp),
            "icmp" | "icmpv6" | "ipv6-icmp" => Some(Protocol::Icmp),
            "any" | "all" => Some(Protocol::Any),
            _ => None,
        }
    }
}

/// One firewall rule, normalized across backends. `raw` keeps the exact
/// backend line so nothing the parser did not understand is hidden.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// Stable-ish id within a snapshot: backend + index/handle/number.
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub action: Action,
    pub direction: Direction,
    pub protocol: Protocol,
    /// Inclusive port range, when the rule is port-scoped.
    pub ports: Option<(u16, u16)>,
    /// Application path/name, when the rule is app-scoped.
    pub app: Option<String>,
    /// Source (inbound) or destination (outbound) address/CIDR, if scoped.
    pub remote: Option<String>,
    pub profile: Profile,
    pub backend: Backend,
    /// nftables handle (needed for exact deletion), when known.
    pub handle: Option<u64>,
    /// ufw rule number (needed for exact deletion), when known.
    pub number: Option<u32>,
    pub raw: String,
}

impl Rule {
    pub fn new_port(
        name: &str,
        action: Action,
        direction: Direction,
        protocol: Protocol,
        ports: (u16, u16),
        profile: Profile,
        backend: Backend,
    ) -> Rule {
        Rule {
            id: format!("new:{name}"),
            name: name.to_string(),
            enabled: true,
            action,
            direction,
            protocol,
            ports: Some(ports),
            app: None,
            remote: None,
            profile,
            backend,
            handle: None,
            number: None,
            raw: String::new(),
        }
    }

    pub fn new_app(
        name: &str,
        action: Action,
        direction: Direction,
        app: &str,
        profile: Profile,
        backend: Backend,
    ) -> Rule {
        Rule {
            id: format!("new:{name}"),
            name: name.to_string(),
            enabled: true,
            action,
            direction,
            protocol: Protocol::Any,
            ports: None,
            app: Some(app.to_string()),
            remote: None,
            profile,
            backend,
            handle: None,
            number: None,
            raw: String::new(),
        }
    }

    pub fn target_label(&self) -> String {
        if let Some(app) = &self.app {
            return app.clone();
        }
        match self.ports {
            Some((a, b)) if a == b => format!("port {a}/{}", self.protocol.label()),
            Some((a, b)) => format!("ports {a}-{b}/{}", self.protocol.label()),
            None => match &self.remote {
                Some(r) => r.clone(),
                None => "any".to_string(),
            },
        }
    }

    /// Validate a rule the user/agent wants to create. Returns every
    /// problem found (not just the first) so the dialog can show them all.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errs = Vec::new();
        let name = self.name.trim();
        if name.is_empty() {
            errs.push("Rule name must not be empty".into());
        }
        if name.len() > 64 {
            errs.push("Rule name must be at most 64 characters".into());
        }
        // Names land inside backend comments / netsh name= — keep them to
        // a safe alphabet so a name can never break out into argv syntax.
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " -_./".contains(c))
        {
            errs.push("Rule name may only contain letters, digits, space, - _ . /".into());
        }
        match (self.ports, &self.app) {
            (None, None) => errs.push("Rule needs a port or an application".into()),
            (Some(_), Some(_)) => {
                errs.push("Rule is either port-scoped or app-scoped, not both".into())
            }
            _ => {}
        }
        if let Some((a, b)) = self.ports {
            if a == 0 || b == 0 {
                errs.push("Ports start at 1 (0 is not a real port)".into());
            }
            if a > b {
                errs.push(format!("Port range {a}-{b} is backwards"));
            }
            if self.protocol == Protocol::Icmp {
                errs.push("ICMP has no ports; pick TCP or UDP".into());
            }
        }
        if let Some(app) = &self.app {
            if app.trim().is_empty() {
                errs.push("Application path must not be empty".into());
            }
            if app.contains('"') || app.contains('\n') {
                errs.push("Application path contains illegal characters".into());
            }
        }
        if let Some(remote) = &self.remote {
            if !valid_remote(remote) {
                errs.push(format!(
                    "'{remote}' is not a valid IPv4/IPv6 address or CIDR range"
                ));
            }
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs)
        }
    }

    /// Non-blocking safety warnings for the confirmation dialog.
    pub fn warnings(&self) -> Vec<String> {
        let mut w = Vec::new();
        if self.action == Action::Block && self.direction == Direction::Inbound {
            if let Some((a, b)) = self.ports {
                if a <= 22 && 22 <= b {
                    w.push("This blocks inbound SSH (port 22). On a remote machine you could lock yourself out.".into());
                }
            }
        }
        if self.action == Action::Allow
            && self.direction == Direction::Inbound
            && self.remote.is_none()
        {
            if let Some((a, b)) = self.ports {
                for (port, svc) in [
                    (22, "SSH"),
                    (3389, "Remote Desktop"),
                    (445, "SMB file sharing"),
                    (23, "Telnet"),
                ] {
                    if a <= port && port <= b {
                        w.push(format!(
                            "This opens {svc} (port {port}) to every source address. Consider limiting the source."
                        ));
                    }
                }
            }
        }
        if self.profile == Profile::Public
            && self.action == Action::Allow
            && self.direction == Direction::Inbound
        {
            w.push(
                "Allowing inbound traffic on the Public profile exposes it on untrusted networks."
                    .into(),
            );
        }
        w
    }

    pub fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        let hay = format!(
            "{} {} {} {} {} {} {} {}",
            self.name,
            self.action.label(),
            self.direction.label(),
            self.protocol.label(),
            self.target_label(),
            self.profile.label(),
            self.backend.label(),
            self.raw
        )
        .to_ascii_lowercase();
        q.split_whitespace().all(|term| hay.contains(term))
    }
}

pub fn valid_remote(s: &str) -> bool {
    let (addr, prefix) = match s.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (s, None),
    };
    let ip: std::net::IpAddr = match addr.parse() {
        Ok(ip) => ip,
        Err(_) => return false,
    };
    match prefix {
        None => true,
        Some(p) => match p.parse::<u32>() {
            Ok(n) => n <= if ip.is_ipv4() { 32 } else { 128 },
            Err(_) => false,
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirewallStatus {
    pub backend: Backend,
    /// Backend present AND readable on this machine right now.
    pub available: bool,
    /// Some(true/false) when the backend reported it; None = unknown.
    pub enabled: Option<bool>,
    pub profile: Profile,
    pub default_inbound: Option<Action>,
    pub default_outbound: Option<Action>,
    /// Human explanation, especially when unavailable. Never blank.
    pub detail: String,
    /// Running with root/admin rights right now.
    pub privileged: bool,
}

impl Default for FirewallStatus {
    fn default() -> Self {
        FirewallStatus {
            backend: Backend::None,
            available: false,
            enabled: None,
            profile: Profile::All,
            default_inbound: None,
            default_outbound: None,
            detail: "Not probed yet".into(),
            privileged: is_privileged(),
        }
    }
}

impl FirewallStatus {
    pub fn headline(&self) -> String {
        if !self.available {
            return "Firewall status unavailable".into();
        }
        match self.enabled {
            Some(true) => format!("Firewall is on ({})", self.backend.label()),
            Some(false) => format!("Firewall is OFF ({})", self.backend.label()),
            None => format!("Firewall present ({})", self.backend.label()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub status: FirewallStatus,
    pub rules: Vec<Rule>,
    /// Non-fatal notes (e.g. "ufw present but needs root; fell back to nft").
    pub warnings: Vec<String>,
}

impl Snapshot {
    pub fn search<'a>(&'a self, query: &str) -> Vec<&'a Rule> {
        self.rules.iter().filter(|r| r.matches(query)).collect()
    }
    pub fn get(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.id == id)
    }
    pub fn counts(&self) -> (usize, usize, usize) {
        let allow = self
            .rules
            .iter()
            .filter(|r| r.action == Action::Allow)
            .count();
        let block = self
            .rules
            .iter()
            .filter(|r| r.action == Action::Block)
            .count();
        (self.rules.len(), allow, block)
    }
}

// ---------------------------------------------------------------- parsers

fn action_word(w: &str) -> Option<Action> {
    match w.to_ascii_uppercase().as_str() {
        "ALLOW" | "ACCEPT" | "PASS" => Some(Action::Allow),
        "DENY" | "DROP" | "REJECT" | "BLOCK" => Some(Action::Block),
        "LIMIT" => Some(Action::Limit),
        "LOG" => Some(Action::Log),
        _ => None,
    }
}

/// Parse `ufw status numbered` (also accepts plain `ufw status verbose`).
/// Real sample lines:
///   Status: active
///   Default: deny (incoming), allow (outgoing), disabled (routed)
///   [ 1] 22/tcp                     ALLOW IN    Anywhere
///   [ 2] 8080                       DENY IN     192.168.1.0/24
///   [ 3] Anywhere                   ALLOW OUT   10.0.0.5 22/tcp
pub fn parse_ufw_status(text: &str) -> Snapshot {
    let mut snap = Snapshot::default();
    snap.status.backend = Backend::Ufw;
    snap.status.available = true;
    snap.status.detail = "Read from ufw".into();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Status:") {
            snap.status.enabled = Some(rest.trim().eq_ignore_ascii_case("active"));
            continue;
        }
        if let Some(rest) = line.strip_prefix("Default:") {
            for part in rest.split(',') {
                let part = part.trim();
                if part.contains("(incoming)") {
                    snap.status.default_inbound =
                        action_word(part.split_whitespace().next().unwrap_or(""));
                } else if part.contains("(outgoing)") {
                    snap.status.default_outbound =
                        action_word(part.split_whitespace().next().unwrap_or(""));
                }
            }
            continue;
        }
        // Numbered rule: [ n] <to> <ACTION> <IN|OUT> <from>
        let Some(close) = line.find(']') else {
            continue;
        };
        if !line.starts_with('[') {
            continue;
        }
        let number: Option<u32> = line[1..close].trim().parse().ok();
        let body = line[close + 1..].trim();
        let cols: Vec<&str> = body.split_whitespace().collect();
        // Find the action column; everything before it is "To".
        let Some(ai) = cols.iter().position(|c| action_word(c).is_some()) else {
            continue;
        };
        let action = action_word(cols[ai]).unwrap();
        let direction = match cols.get(ai + 1).map(|s| s.to_ascii_uppercase()).as_deref() {
            Some("OUT") => Direction::Outbound,
            _ => Direction::Inbound,
        };
        let to = cols[..ai].join(" ");
        let from = cols[ai + 2..].join(" ");
        let (ports, protocol, app) = parse_ufw_target(&to);
        let remote = if from.is_empty() || from.eq_ignore_ascii_case("anywhere") {
            None
        } else {
            Some(from.clone())
        };
        let name = match (&app, ports) {
            (Some(a), _) => a.clone(),
            (None, Some((a, b))) if a == b => format!("Port {a}"),
            (None, Some((a, b))) => format!("Ports {a}-{b}"),
            _ => to.clone(),
        };
        snap.rules.push(Rule {
            id: format!(
                "ufw:{}",
                number
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| snap.rules.len().to_string())
            ),
            name,
            enabled: true,
            action,
            direction,
            protocol,
            ports,
            app,
            remote,
            profile: Profile::All,
            backend: Backend::Ufw,
            handle: None,
            number,
            raw: line.to_string(),
        });
    }
    snap
}

/// ufw "To" column: `22/tcp`, `6000:6007/udp`, `OpenSSH`, `Anywhere`.
fn parse_ufw_target(to: &str) -> (Option<(u16, u16)>, Protocol, Option<String>) {
    let to = to.trim();
    let (spec, proto) = match to.rsplit_once('/') {
        Some((s, p)) if Protocol::parse(p).is_some() => (s, Protocol::parse(p).unwrap()),
        _ => (to, Protocol::TcpUdp),
    };
    let ports = if let Some((a, b)) = spec.split_once(':') {
        match (a.parse::<u16>(), b.parse::<u16>()) {
            (Ok(a), Ok(b)) => Some((a, b)),
            _ => None,
        }
    } else if spec.contains(',') {
        // 80,443 — span; raw line keeps the exact list.
        let nums: Vec<u16> = spec.split(',').filter_map(|s| s.parse().ok()).collect();
        match (nums.iter().min(), nums.iter().max()) {
            (Some(&lo), Some(&hi)) => Some((lo, hi)),
            _ => None,
        }
    } else {
        spec.parse::<u16>().ok().map(|p| (p, p))
    };
    match ports {
        Some(p) => (Some(p), proto, None),
        None => {
            if to.eq_ignore_ascii_case("anywhere") {
                (None, Protocol::Any, None)
            } else {
                // Application profile name (OpenSSH, Nginx Full, …).
                (None, Protocol::Any, Some(to.to_string()))
            }
        }
    }
}

/// Parse `nft list ruleset` (optionally `nft -a` for handles).
/// Understands chain policies and the common rule shapes:
///   tcp dport 22 accept
///   tcp dport { 80, 443 } accept comment "web"
///   ip saddr 10.0.0.0/8 tcp dport 5432 drop
///   udp sport 53 accept
/// Lines it does not fully understand are still listed with raw text.
pub fn parse_nft_ruleset(text: &str) -> Snapshot {
    let mut snap = Snapshot::default();
    snap.status.backend = Backend::Nftables;
    snap.status.available = true;
    snap.status.enabled = Some(true);
    snap.status.detail = "Read from nftables ruleset".into();
    let mut chain = String::new();
    let mut direction = Direction::Inbound;
    for raw_line in text.lines() {
        let line = raw_line.trim().trim_end_matches(';');
        if let Some(rest) = line.strip_prefix("chain ") {
            chain = rest.trim_end_matches('{').trim().to_string();
            direction = match chain.to_ascii_lowercase().as_str() {
                "output" | "out" => Direction::Outbound,
                "forward" => Direction::Forward,
                _ => Direction::Inbound,
            };
            continue;
        }
        if line.starts_with("type ") && line.contains("policy") {
            // type filter hook input priority 0; policy drop;
            if let Some(pol) = line.rsplit("policy").next() {
                let act = action_word(pol.trim().trim_end_matches(';'));
                if line.contains("hook input") {
                    snap.status.default_inbound = act;
                } else if line.contains("hook output") {
                    snap.status.default_outbound = act;
                }
            }
            continue;
        }
        if line.is_empty()
            || line.starts_with("table ")
            || line.starts_with("set ")
            || line.starts_with("elements")
            || line == "}"
            || line == "{"
            || line.starts_with('#')
        {
            continue;
        }
        // A rule line must contain a verdict to be listed as a rule.
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(action) = words.iter().find_map(|w| action_word(w)) else {
            continue;
        };
        let protocol = if words.contains(&"tcp") {
            Protocol::Tcp
        } else if words.contains(&"udp") {
            Protocol::Udp
        } else if words.iter().any(|w| w.starts_with("icmp")) {
            Protocol::Icmp
        } else {
            Protocol::Any
        };
        let ports = nft_ports(line);
        let remote = nft_remote(line);
        let handle = line
            .rsplit("# handle ")
            .next()
            .and_then(|h| h.trim().parse::<u64>().ok())
            .filter(|_| line.contains("# handle "));
        let comment = extract_quoted(line, "comment");
        let name = comment.unwrap_or_else(|| match ports {
            Some((a, b)) if a == b => format!("{chain} port {a}"),
            Some((a, b)) => format!("{chain} ports {a}-{b}"),
            None => format!("{chain} rule"),
        });
        let idx = snap.rules.len();
        snap.rules.push(Rule {
            id: match handle {
                Some(h) => format!("nft:{chain}:{h}"),
                None => format!("nft:{chain}:{idx}"),
            },
            name,
            enabled: true,
            action,
            direction,
            protocol,
            ports,
            app: None,
            remote,
            profile: Profile::All,
            backend: Backend::Nftables,
            handle,
            number: None,
            raw: line.to_string(),
        });
    }
    snap
}

fn nft_ports(line: &str) -> Option<(u16, u16)> {
    for key in ["dport", "sport"] {
        if let Some(pos) = line.find(key) {
            let rest = line[pos + key.len()..].trim_start();
            if let Some(set) = rest.strip_prefix('{') {
                // { 80, 443 } — represent as min-max span, raw keeps truth.
                let inside = set.split('}').next().unwrap_or("");
                let nums: Vec<u16> = inside
                    .split(',')
                    .filter_map(|s| s.trim().parse().ok())
                    .collect();
                if let (Some(&lo), Some(&hi)) = (nums.iter().min(), nums.iter().max()) {
                    return Some((lo, hi));
                }
            }
            let tok = rest.split_whitespace().next().unwrap_or("");
            if let Some((a, b)) = tok.split_once('-') {
                if let (Ok(a), Ok(b)) = (a.parse(), b.parse()) {
                    return Some((a, b));
                }
            }
            if let Ok(p) = tok.parse::<u16>() {
                return Some((p, p));
            }
        }
    }
    None
}

fn nft_remote(line: &str) -> Option<String> {
    for key in ["saddr ", "daddr "] {
        if let Some(pos) = line.find(key) {
            let tok = line[pos + key.len()..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches(|c| c == '{' || c == '}' || c == ',');
            if valid_remote(tok) {
                return Some(tok.to_string());
            }
        }
    }
    None
}

fn extract_quoted(line: &str, key: &str) -> Option<String> {
    let pos = line.find(key)?;
    let rest = &line[pos + key.len()..];
    let start = rest.find('"')? + 1;
    let end = rest[start..].find('"')? + start;
    Some(rest[start..end].to_string())
}

/// Parse `iptables -S` output:
///   -P INPUT DROP
///   -A INPUT -p tcp -m tcp --dport 22 -j ACCEPT
///   -A INPUT -s 10.0.0.0/8 -p tcp --dport 5432 -j DROP -m comment --comment "db"
pub fn parse_iptables_s(text: &str) -> Snapshot {
    let mut snap = Snapshot::default();
    snap.status.backend = Backend::Iptables;
    snap.status.available = true;
    snap.status.enabled = Some(true);
    snap.status.detail = "Read from iptables".into();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.len() >= 3 && words[0] == "-P" {
            let act = action_word(words[2]);
            match words[1] {
                "INPUT" => snap.status.default_inbound = act,
                "OUTPUT" => snap.status.default_outbound = act,
                _ => {}
            }
            continue;
        }
        if words.len() < 2 || words[0] != "-A" {
            continue;
        }
        let chain = words[1];
        let direction = match chain {
            "OUTPUT" => Direction::Outbound,
            "FORWARD" => Direction::Forward,
            _ => Direction::Inbound,
        };
        let arg = |flag: &str| -> Option<&str> {
            words
                .iter()
                .position(|w| *w == flag)
                .and_then(|i| words.get(i + 1).copied())
        };
        let action = arg("-j").and_then(action_word).unwrap_or(Action::Log);
        let protocol = arg("-p").and_then(Protocol::parse).unwrap_or(Protocol::Any);
        let ports = arg("--dport").or_else(|| arg("--sport")).and_then(|v| {
            if let Some((a, b)) = v.split_once(':') {
                match (a.parse(), b.parse()) {
                    (Ok(a), Ok(b)) => Some((a, b)),
                    _ => None,
                }
            } else {
                v.parse::<u16>().ok().map(|p| (p, p))
            }
        });
        let remote = arg("-s").or_else(|| arg("-d")).map(|s| s.to_string());
        let comment = extract_quoted(line, "--comment");
        let name = comment.unwrap_or_else(|| match ports {
            Some((a, b)) if a == b => format!("{chain} port {a}"),
            Some((a, b)) => format!("{chain} ports {a}-{b}"),
            None => format!("{chain} rule"),
        });
        let idx = snap.rules.len();
        snap.rules.push(Rule {
            id: format!("iptables:{chain}:{idx}"),
            name,
            enabled: true,
            action,
            direction,
            protocol,
            ports,
            app: None,
            remote,
            profile: Profile::All,
            backend: Backend::Iptables,
            handle: None,
            number: None,
            raw: line.to_string(),
        });
    }
    snap
}

/// Parse `pfctl -sr` lines (macOS):
///   pass in proto tcp from any to any port 22
///   block drop in proto udp from 10.0.0.0/8 to any port 53
pub fn parse_pf_rules(text: &str) -> Snapshot {
    let mut snap = Snapshot::default();
    snap.status.backend = Backend::MacPf;
    snap.status.available = true;
    snap.status.detail = "Read from pf".into();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(action) = words.first().and_then(|w| action_word(w)) else {
            continue;
        };
        let direction = if words.contains(&"out") {
            Direction::Outbound
        } else {
            Direction::Inbound
        };
        let protocol = words
            .iter()
            .position(|w| *w == "proto")
            .and_then(|i| words.get(i + 1))
            .and_then(|p| Protocol::parse(p))
            .unwrap_or(Protocol::Any);
        let ports = words
            .iter()
            .position(|w| *w == "port")
            .and_then(|i| words.get(i + 1))
            .and_then(|v| v.parse::<u16>().ok())
            .map(|p| (p, p));
        let idx = snap.rules.len();
        snap.rules.push(Rule {
            id: format!("pf:{idx}"),
            name: match ports {
                Some((a, _)) => format!("pf port {a}"),
                None => "pf rule".into(),
            },
            enabled: true,
            action,
            direction,
            protocol,
            ports,
            app: None,
            remote: None,
            profile: Profile::All,
            backend: Backend::MacPf,
            handle: None,
            number: None,
            raw: line.to_string(),
        });
    }
    snap
}

/// Parse one `netsh advfirewall firewall show rule name=all`
/// record block (Windows).
pub fn parse_netsh_rule(text: &str) -> Option<Rule> {
    let get = |key: &str| -> Option<String> {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.trim().eq_ignore_ascii_case(key) {
                Some(v.trim().to_string())
            } else {
                None
            }
        })
    };
    let name = get("Rule Name")?;
    let action = get("Action")
        .and_then(|a| action_word(&a))
        .unwrap_or(Action::Block);
    let direction = match get("Direction").as_deref() {
        Some(d) if d.eq_ignore_ascii_case("Out") => Direction::Outbound,
        _ => Direction::Inbound,
    };
    let protocol = get("Protocol")
        .and_then(|p| Protocol::parse(&p))
        .unwrap_or(Protocol::Any);
    let ports = get("LocalPort").and_then(|p| {
        if let Some((a, b)) = p.split_once('-') {
            match (a.trim().parse(), b.trim().parse()) {
                (Ok(a), Ok(b)) => Some((a, b)),
                _ => None,
            }
        } else {
            p.parse::<u16>().ok().map(|p| (p, p))
        }
    });
    let app = get("Program").filter(|p| !p.eq_ignore_ascii_case("Any"));
    let profile = match get("Profiles").as_deref() {
        Some(p)
            if p.to_ascii_lowercase().contains("public")
                && !p.to_ascii_lowercase().contains("private") =>
        {
            Profile::Public
        }
        Some(p)
            if p.to_ascii_lowercase().contains("private")
                && !p.to_ascii_lowercase().contains("public") =>
        {
            Profile::Home
        }
        _ => Profile::All,
    };
    Some(Rule {
        id: format!("windows:{name}"),
        name,
        enabled: get("Enabled")
            .map(|e| e.eq_ignore_ascii_case("Yes"))
            .unwrap_or(true),
        action,
        direction,
        protocol,
        ports,
        app,
        remote: get("RemoteIP").filter(|r| !r.eq_ignore_ascii_case("Any")),
        profile,
        backend: Backend::WindowsDefender,
        handle: None,
        number: None,
        raw: text.trim().to_string(),
    })
}

// ---------------------------------------------------------------- probing

pub fn is_privileged() -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // Effective uid from /proc (Linux) — no libc dependency needed.
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("Uid:") {
                    let fields: Vec<&str> = rest.split_whitespace().collect();
                    if let Some(euid) = fields.get(1) {
                        return *euid == "0";
                    }
                }
            }
        }
        std::env::var("USER").map(|u| u == "root").unwrap_or(false)
    }
    #[cfg(windows)]
    {
        winmac::is_privileged_windows()
    }
    #[cfg(all(unix, target_os = "macos"))]
    {
        winmac::is_privileged_macos()
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

fn which(prog: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let cand = dir.join(prog);
        if cand.is_file() {
            return Some(cand);
        }
    }
    // Firewall tools often live in sbin, which may not be on a user PATH.
    for dir in ["/usr/sbin", "/sbin", "/usr/bin", "/bin"] {
        let cand = std::path::Path::new(dir).join(prog);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn run_capture(prog: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("could not run {prog}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if stderr.is_empty() {
            stdout.trim().to_string()
        } else {
            stderr
        };
        Err(format!(
            "{prog} {} failed: {}",
            args.join(" "),
            first_line(&msg)
        ))
    }
}

#[cfg(target_os = "linux")]
fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("").trim()
}

/// Probe the machine. Linux: try ufw, then nftables, then iptables —
/// first backend that actually answers wins; failures are reported as
/// warnings, never papered over with invented rules. Windows reads
/// `netsh advfirewall`; macOS reads `socketfilterfw` + `pfctl`.
pub fn detect_snapshot() -> Snapshot {
    #[cfg(target_os = "linux")]
    {
        detect_linux()
    }
    #[cfg(target_os = "windows")]
    {
        winmac::detect_windows()
    }
    #[cfg(target_os = "macos")]
    {
        winmac::detect_macos()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        stub_snapshot(Backend::None, "No firewall backend for this platform yet.")
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn stub_snapshot(backend: Backend, detail: &str) -> Snapshot {
    Snapshot {
        status: FirewallStatus {
            backend,
            available: false,
            enabled: None,
            profile: Profile::All,
            default_inbound: None,
            default_outbound: None,
            detail: detail.to_string(),
            privileged: is_privileged(),
        },
        rules: Vec::new(),
        warnings: vec![detail.to_string()],
    }
}

#[cfg(target_os = "linux")]
fn detect_linux() -> Snapshot {
    let mut warnings = Vec::new();
    let mut present: Vec<&str> = Vec::new();

    if let Some(ufw) = which("ufw") {
        present.push("ufw");
        match run_capture(&ufw.to_string_lossy(), &["status", "numbered"]) {
            Ok(text) if text.contains("Status:") => {
                let mut snap = parse_ufw_status(&text);
                snap.warnings = warnings;
                return snap;
            }
            Ok(_) => warnings.push("ufw answered but its output was not understood".into()),
            Err(e) => warnings.push(format!("{e} (ufw usually needs root)")),
        }
    }
    if let Some(nft) = which("nft") {
        present.push("nft");
        match run_capture(&nft.to_string_lossy(), &["-a", "list", "ruleset"]) {
            Ok(text) => {
                let mut snap = parse_nft_ruleset(&text);
                if snap.rules.is_empty() && text.trim().is_empty() {
                    snap.status.enabled = Some(false);
                    snap.status.detail =
                        "nftables is present but the ruleset is empty: no filtering rules are loaded".into();
                }
                snap.warnings = warnings;
                return snap;
            }
            Err(e) => warnings.push(e),
        }
    }
    if let Some(ipt) = which("iptables") {
        present.push("iptables");
        match run_capture(&ipt.to_string_lossy(), &["-S"]) {
            Ok(text) => {
                let mut snap = parse_iptables_s(&text);
                snap.warnings = warnings;
                return snap;
            }
            Err(e) => warnings.push(e),
        }
    }

    let detail = if present.is_empty() {
        "No firewall tool found (looked for ufw, nft, iptables). Install ufw or nftables, or check that /usr/sbin is reachable.".to_string()
    } else {
        format!(
            "Firewall tools are installed ({}) but none could be read. This usually means the process lacks CAP_NET_ADMIN / root (common in containers), or the kernel firewall is not accessible from here.",
            present.join(", ")
        )
    };
    Snapshot {
        status: FirewallStatus {
            backend: Backend::None,
            available: false,
            enabled: None,
            profile: Profile::All,
            default_inbound: None,
            default_outbound: None,
            detail: detail.clone(),
            privileged: is_privileged(),
        },
        rules: Vec::new(),
        warnings: {
            warnings.push(detail);
            warnings
        },
    }
}

/// Demo rules for `--demo` renders/marketing. Clearly labelled as demo
/// in the status detail; never mixed into a real probe.
pub fn demo_snapshot() -> Snapshot {
    let mk = |name: &str,
              action,
              direction,
              protocol,
              ports,
              app: Option<&str>,
              remote: Option<&str>,
              profile| Rule {
        id: format!("demo:{name}"),
        name: name.into(),
        enabled: true,
        action,
        direction,
        protocol,
        ports,
        app: app.map(|s| s.to_string()),
        remote: remote.map(|s| s.to_string()),
        profile,
        backend: Backend::Ufw,
        handle: None,
        number: None,
        raw: String::new(),
    };
    Snapshot {
        status: FirewallStatus {
            backend: Backend::Ufw,
            available: true,
            enabled: Some(true),
            profile: Profile::Home,
            default_inbound: Some(Action::Block),
            default_outbound: Some(Action::Allow),
            detail: "Demo data (not this machine)".into(),
            privileged: false,
        },
        rules: vec![
            mk(
                "SSH",
                Action::Limit,
                Direction::Inbound,
                Protocol::Tcp,
                Some((22, 22)),
                None,
                None,
                Profile::Home,
            ),
            mk(
                "Web server",
                Action::Allow,
                Direction::Inbound,
                Protocol::Tcp,
                Some((80, 80)),
                None,
                None,
                Profile::All,
            ),
            mk(
                "Web server TLS",
                Action::Allow,
                Direction::Inbound,
                Protocol::Tcp,
                Some((443, 443)),
                None,
                None,
                Profile::All,
            ),
            mk(
                "File sharing (SMB)",
                Action::Allow,
                Direction::Inbound,
                Protocol::Tcp,
                Some((445, 445)),
                None,
                Some("192.168.1.0/24"),
                Profile::Home,
            ),
            mk(
                "Telnet",
                Action::Block,
                Direction::Inbound,
                Protocol::Tcp,
                Some((23, 23)),
                None,
                None,
                Profile::All,
            ),
            mk(
                "Game server",
                Action::Allow,
                Direction::Inbound,
                Protocol::Udp,
                Some((27015, 27015)),
                None,
                None,
                Profile::Home,
            ),
            mk(
                "CrabbyFiles nearby share",
                Action::Allow,
                Direction::Inbound,
                Protocol::Tcp,
                Some((47811, 47811)),
                None,
                Some("192.168.1.0/24"),
                Profile::Home,
            ),
            mk(
                "Block tracker DNS",
                Action::Block,
                Direction::Outbound,
                Protocol::Udp,
                Some((53, 53)),
                None,
                Some("203.0.113.53"),
                Profile::All,
            ),
        ],
        warnings: Vec::new(),
    }
}

// ---------------------------------------------------------------- planning

/// An exact, inspectable command. Nothing runs until the user confirms
/// this argv in a dialog (or an agent with permission + confirmation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedCommand {
    program: String,
    args: Vec<String>,
    summary: String,
    requires_privilege: bool,
    destructive: bool,
    warnings: Vec<String>,
}

impl PlannedCommand {
    pub fn program(&self) -> &str {
        &self.program
    }
    pub fn args(&self) -> &[String] {
        &self.args
    }
    pub fn summary(&self) -> &str {
        &self.summary
    }
    pub fn requires_privilege(&self) -> bool {
        self.requires_privilege
    }
    pub fn destructive(&self) -> bool {
        self.destructive
    }
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
    pub fn display(&self) -> String {
        let mut s = self.program.clone();
        for a in &self.args {
            s.push(' ');
            if a.chars().any(|c| c.is_whitespace()) {
                s.push_str(&format!("\"{a}\""));
            } else {
                s.push_str(a);
            }
        }
        s
    }
}

fn proto_word(p: Protocol) -> &'static str {
    match p {
        Protocol::Tcp => "tcp",
        Protocol::Udp => "udp",
        _ => "tcp",
    }
}

pub fn plan_create(rule: &Rule, backend: Backend) -> Result<PlannedCommand, String> {
    rule.validate().map_err(|e| e.join("; "))?;
    let warnings = rule.warnings();
    let summary = format!(
        "{} {} {} on {}",
        rule.action.label(),
        rule.direction.label().to_ascii_lowercase(),
        rule.target_label(),
        rule.profile.label()
    );
    let mk = |program: &str, args: Vec<String>| PlannedCommand {
        program: program.into(),
        args,
        summary: summary.clone(),
        requires_privilege: true,
        destructive: false,
        warnings: warnings.clone(),
    };
    match backend {
        Backend::Ufw => {
            if rule.app.is_some() {
                return Err("ufw app profiles are predefined (OpenSSH, Nginx…); arbitrary app rules need Windows Defender. Create a port rule instead.".into());
            }
            let (a, b) = rule.ports.unwrap();
            let verb = match rule.action {
                Action::Allow => "allow",
                Action::Block => "deny",
                Action::Limit => "limit",
                Action::Log => return Err("ufw has no log-only rule verb".into()),
            };
            let dir = if rule.direction == Direction::Outbound { "out" } else { "in" };
            let port_spec = if a == b {
                format!("{a}/{}", proto_word(rule.protocol))
            } else {
                format!("{a}:{b}/{}", proto_word(rule.protocol))
            };
            let mut args = vec![verb.into(), dir.into()];
            if let Some(remote) = &rule.remote {
                args.extend(["from".into(), remote.clone(), "to".into(), "any".into(), "port".into(), port_spec]);
            } else {
                args.push(port_spec);
            }
            args.extend(["comment".into(), format!("crabby: {}", rule.name)]);
            Ok(mk("ufw", args))
        }
        Backend::Nftables => {
            if rule.app.is_some() {
                return Err("nftables cannot scope rules to an application; use a port rule".into());
            }
            let (a, b) = rule.ports.unwrap();
            let chain = match rule.direction {
                Direction::Outbound => "output",
                Direction::Forward => "forward",
                Direction::Inbound => "input",
            };
            let verdict = match rule.action {
                Action::Allow | Action::Limit => "accept",
                Action::Block => "drop",
                Action::Log => "log",
            };
            let port_spec = if a == b { a.to_string() } else { format!("{a}-{b}") };
            let mut expr = String::new();
            if let Some(remote) = &rule.remote {
                let fam = if remote.contains(':') { "ip6" } else { "ip" };
                let addr_key = if rule.direction == Direction::Outbound { "daddr" } else { "saddr" };
                expr.push_str(&format!("{fam} {addr_key} {remote} "));
            }
            expr.push_str(&format!(
                "{} dport {} {} comment \"crabby: {}\"",
                proto_word(rule.protocol),
                port_spec,
                verdict,
                rule.name
            ));
            Ok(mk("nft", vec!["add".into(), "rule".into(), "inet".into(), "filter".into(), chain.into(), expr]))
        }
        Backend::Iptables => {
            if rule.app.is_some() {
                return Err("iptables cannot scope rules to an application; use a port rule".into());
            }
            let (a, b) = rule.ports.unwrap();
            let chain = match rule.direction {
                Direction::Outbound => "OUTPUT",
                Direction::Forward => "FORWARD",
                Direction::Inbound => "INPUT",
            };
            let target = match rule.action {
                Action::Allow | Action::Limit => "ACCEPT",
                Action::Block => "DROP",
                Action::Log => "LOG",
            };
            let port_spec = if a == b { a.to_string() } else { format!("{a}:{b}") };
            let mut args = vec!["-A".into(), chain.into()];
            if let Some(remote) = &rule.remote {
                let flag = if rule.direction == Direction::Outbound { "-d" } else { "-s" };
                args.extend([flag.into(), remote.clone()]);
            }
            args.extend([
                "-p".into(),
                proto_word(rule.protocol).into(),
                "--dport".into(),
                port_spec,
                "-j".into(),
                target.into(),
                "-m".into(),
                "comment".into(),
                "--comment".into(),
                format!("crabby: {}", rule.name),
            ]);
            Ok(mk("iptables", args))
        }
        Backend::WindowsDefender => {
            let dir = if rule.direction == Direction::Outbound { "out" } else { "in" };
            let action = if rule.action == Action::Allow { "allow" } else { "block" };
            let profile = match rule.profile {
                Profile::Home => "private",
                Profile::Public => "public",
                Profile::All => "any",
            };
            let mut args = vec![
                "advfirewall".into(),
                "firewall".into(),
                "add".into(),
                "rule".into(),
                format!("name=Crabby: {}", rule.name),
                format!("dir={dir}"),
                format!("action={action}"),
                format!("profile={profile}"),
            ];
            if let Some(app) = &rule.app {
                args.push(format!("program={app}"));
                args.push("enable=yes".into());
            } else {
                let (a, b) = rule.ports.unwrap();
                let port_spec = if a == b { a.to_string() } else { format!("{a}-{b}") };
                args.push(format!("protocol={}", proto_word(rule.protocol).to_ascii_uppercase()));
                args.push(format!("localport={port_spec}"));
            }
            if let Some(remote) = &rule.remote {
                args.push(format!("remoteip={remote}"));
            }
            Ok(mk("netsh", args))
        }
        Backend::MacPf => match &rule.app {
            // Application Firewall rules are per-app; socketfilterfw
            // is the supported CLI for them.
            Some(app) => {
                let verb = if rule.action == Action::Allow {
                    "--unblockapp"
                } else {
                    "--blockapp"
                };
                Ok(mk(
                    "/usr/libexec/ApplicationFirewall/socketfilterfw",
                    vec![verb.into(), app.clone()],
                ))
            }
            None => Err(
                "macOS port rules need a pf anchor file plus pfctl reload as root, which is not wired up yet. App rules are supported via socketfilterfw. No command was planned."
                    .into(),
            ),
        },
        Backend::None => Err("No firewall backend detected; cannot plan a rule".into()),
    }
}

pub fn plan_delete(rule: &Rule) -> Result<PlannedCommand, String> {
    let summary = format!("Delete rule '{}' ({})", rule.name, rule.target_label());
    let mk = |program: &str, args: Vec<String>| PlannedCommand {
        program: program.into(),
        args,
        summary: summary.clone(),
        requires_privilege: true,
        destructive: true,
        warnings: vec!["Deleting a rule takes effect immediately.".into()],
    };
    match rule.backend {
        Backend::Ufw => {
            let n = rule
                .number
                .ok_or("ufw rule number unknown; refresh before deleting")?;
            Ok(mk(
                "ufw",
                vec!["--force".into(), "delete".into(), n.to_string()],
            ))
        }
        Backend::Nftables => {
            let h = rule
                .handle
                .ok_or("nftables handle unknown (needs `nft -a`); refresh before deleting")?;
            let chain = match rule.direction {
                Direction::Outbound => "output",
                Direction::Forward => "forward",
                Direction::Inbound => "input",
            };
            Ok(mk(
                "nft",
                vec![
                    "delete".into(),
                    "rule".into(),
                    "inet".into(),
                    "filter".into(),
                    chain.into(),
                    "handle".into(),
                    h.to_string(),
                ],
            ))
        }
        Backend::Iptables => {
            // -D with the same spec as -A; rebuild from the parsed rule.
            if rule.ports.is_none() {
                return Err(
                    "Only port rules can be deleted by spec; this rule needs manual review".into(),
                );
            }
            let mut create = plan_create(rule, Backend::Iptables)?;
            if let Some(first) = create.args.first_mut() {
                *first = "-D".into();
            }
            create.summary = summary;
            create.destructive = true;
            Ok(create)
        }
        Backend::WindowsDefender => Ok(mk(
            "netsh",
            vec![
                "advfirewall".into(),
                "firewall".into(),
                "delete".into(),
                "rule".into(),
                format!("name={}", rule.name),
            ],
        )),
        Backend::MacPf => match &rule.app {
            Some(app) => Ok(mk(
                "/usr/libexec/ApplicationFirewall/socketfilterfw",
                vec!["--remove".into(), app.clone()],
            )),
            None => Err(
                "pf port rules are managed by the system pf.conf/anchors; deletion from here is not wired up yet".into(),
            ),
        },
        Backend::None => Err("Rule has no backend; nothing to delete".into()),
    }
}

pub fn plan_set_enabled(backend: Backend, enabled: bool) -> Result<PlannedCommand, String> {
    let summary = if enabled {
        "Turn firewall ON"
    } else {
        "Turn firewall OFF"
    }
    .to_string();
    let mk = |program: &str, args: Vec<String>| PlannedCommand {
        program: program.into(),
        args,
        summary: summary.clone(),
        requires_privilege: true,
        destructive: !enabled,
        warnings: if enabled {
            Vec::new()
        } else {
            vec!["Turning the firewall off exposes every listening service.".into()]
        },
    };
    match backend {
        Backend::Ufw => Ok(mk(
            "ufw",
            vec![
                "--force".into(),
                if enabled {
                    "enable".into()
                } else {
                    "disable".into()
                },
            ],
        )),
        Backend::WindowsDefender => Ok(mk(
            "netsh",
            vec![
                "advfirewall".into(),
                "set".into(),
                "allprofiles".into(),
                "state".into(),
                if enabled { "on".into() } else { "off".into() },
            ],
        )),
        Backend::MacPf => Ok(mk(
            "/usr/libexec/ApplicationFirewall/socketfilterfw",
            vec![
                "--setglobalstate".into(),
                if enabled { "on".into() } else { "off".into() },
            ],
        )),
        Backend::Nftables | Backend::Iptables => Err(format!(
            "{} has no single on/off switch; rules and chain policies are the state",
            backend.label()
        )),
        Backend::None => Err("No firewall backend detected".into()),
    }
}

/// Execute a plan. Refuses without explicit confirmation. When the plan
/// needs privilege and we do not have it, escalates via `pkexec` if
/// available (the OS shows its own auth dialog); otherwise fails with
/// instructions instead of pretending.
/// Confirmation token bound to the exact planned argv: a token
/// minted for one command cannot execute another, so the plan the
/// user saw cannot be swapped between confirmation and execution.
/// Honesty: the token is a deterministic SHA-256 binding checksum,
/// not a secret — it is not unguessable, single-use, or expiring,
/// and anyone who knows the argv can recompute it. The host must
/// mint it only after real user confirmation and must never expose
/// minting to the requesting agent; it proves plan identity, not
/// user consent by itself.
pub fn confirmation_token(plan: &PlannedCommand) -> String {
    let mut c = String::from("crabby-firewall-confirm-v1");
    for f in std::iter::once(plan.program.clone()).chain(plan.args.iter().cloned()) {
        c.push_str(&format!("|{}:{}", f.len(), f));
    }
    foundation::crypto::sha256(c.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn execute_plan_with_token(plan: &PlannedCommand, token: &str) -> Result<String, String> {
    if token != confirmation_token(plan) {
        return Err("Confirmation token does not match this exact command; re-confirm".into());
    }
    execute_plan(plan, true)
}

/// Plan enabling/disabling one existing rule where the backend has a
/// real in-place toggle. ufw/nftables/iptables have none: refuse
/// honestly instead of delete+recreate (which would lose identity).
pub fn plan_set_rule_enabled(rule: &Rule, enabled: bool) -> Result<PlannedCommand, String> {
    match rule.backend {
        Backend::WindowsDefender => Ok(PlannedCommand {
            program: "netsh".into(),
            args: vec!["advfirewall".into(), "firewall".into(), "set".into(), "rule".into(),
                format!("name={}", rule.name), "new".into(),
                format!("enable={}", if enabled {"yes"} else {"no"})],
            summary: format!("{} rule {}", if enabled {"Enable"} else {"Disable"}, rule.name),
            requires_privilege: true, destructive: !enabled, warnings: vec![],
        }),
        Backend::MacPf => {
            let app = rule.app.as_deref().ok_or("macOS Application Firewall toggles app rules only; pf port rules need an anchor reload")?;
            Ok(PlannedCommand {
                program: "/usr/libexec/ApplicationFirewall/socketfilterfw".into(),
                args: vec![if enabled {"--unblockapp".into()} else {"--blockapp".into()}, app.into()],
                summary: format!("{} app {}", if enabled {"Unblock"} else {"Block"}, app),
                requires_privilege: true, destructive: !enabled, warnings: vec![],
            })
        }
        b => Err(format!("{} has no in-place rule enable/disable; delete and recreate the rule instead (identity/order would change)", b.label())),
    }
}

pub fn execute_plan(plan: &PlannedCommand, confirmed: bool) -> Result<String, String> {
    if !confirmed {
        return Err("Not confirmed: show the exact command and ask first".into());
    }
    // Defense in depth: PlannedCommand is sealed (only the planners
    // above construct it), but never exec anything outside the known
    // firewall backends even if a future planner regresses.
    if !matches!(
        plan.program.as_str(),
        "ufw"
            | "nft"
            | "iptables"
            | "netsh"
            | "pfctl"
            | "/usr/libexec/ApplicationFirewall/socketfilterfw"
    ) {
        return Err(format!(
            "Refusing to execute non-firewall program {:?}",
            plan.program
        ));
    }
    let (program, args): (String, Vec<String>) =
        if plan.requires_privilege && !is_privileged() && cfg!(target_os = "linux") {
            match which("pkexec") {
                Some(pk) => {
                    let mut a = vec![plan.program.clone()];
                    a.extend(plan.args.iter().cloned());
                    (pk.to_string_lossy().to_string(), a)
                }
                None => {
                    return Err(format!(
                        "This needs root and pkexec is not installed. Run it yourself: sudo {}",
                        plan.display()
                    ))
                }
            }
        } else {
            (plan.program.clone(), plan.args.clone())
        };
    let out = Command::new(&program)
        .args(&args)
        .output()
        .map_err(|e| format!("could not run {program}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(if stdout.is_empty() {
            format!("Done: {}", plan.summary)
        } else {
            stdout
        })
    } else {
        Err(format!(
            "{} failed ({}): {}",
            plan.display(),
            out.status,
            if stderr.is_empty() { stdout } else { stderr }
        ))
    }
}

// ---------------------------------------------------------------- agent API

/// Semantic agent API: an agent never touches argv directly. It lists
/// and gets rules (read), discovers actions, and requests mutations.
/// Every mutation needs (a) the matching permission granted to the
/// session and (b) explicit human confirmation, and every request —
/// granted, denied, or unconfirmed — lands in the audit log. A granted
/// request returns the [`PlannedCommand`] for the host to execute via
/// [`execute_plan`]; the agent layer itself executes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Permission {
    Read,
    CreateRule,
    DeleteRule,
    ToggleFirewall,
}

impl Permission {
    pub fn label(self) -> &'static str {
        match self {
            Permission::Read => "firewall.read",
            Permission::CreateRule => "firewall.create_rule",
            Permission::DeleteRule => "firewall.delete_rule",
            Permission::ToggleFirewall => "firewall.toggle",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentAction {
    pub id: &'static str,
    pub label: &'static str,
    pub permission: Permission,
    pub needs_confirmation: bool,
    pub destructive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    pub seq: u64,
    pub unix: u64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub outcome: String, // "planned" | "denied" | "needs-confirmation" | "read"
    pub detail: String,
    pub prev_hash: String,
    pub hash: String,
}

/// Length-prefixed canonical form, so field boundaries can never be
/// shifted by embedding a separator in e.g. a rule name.
fn audit_hash(e: &AuditEntry) -> String {
    let mut canonical = String::from("crabby-firewall-audit-v1");
    for field in [
        e.seq.to_string(),
        e.unix.to_string(),
        e.actor.clone(),
        e.action.clone(),
        e.target.clone(),
        e.outcome.clone(),
        e.detail.clone(),
        e.prev_hash.clone(),
    ] {
        canonical.push_str(&format!("|{}:{}", field.len(), field));
    }
    foundation::crypto::sha256(canonical.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub struct AgentSession {
    pub actor: String,
    permissions: BTreeSet<Permission>,
    audit: Vec<AuditEntry>,
    seq: u64,
}

impl AgentSession {
    pub fn new(actor: &str, permissions: impl IntoIterator<Item = Permission>) -> Self {
        AgentSession {
            actor: actor.to_string(),
            permissions: permissions.into_iter().collect(),
            audit: Vec::new(),
            seq: 0,
        }
    }
    pub fn read_only(actor: &str) -> Self {
        Self::new(actor, [Permission::Read])
    }
    pub fn has(&self, p: Permission) -> bool {
        self.permissions.contains(&p)
    }
    pub fn audit_log(&self) -> &[AuditEntry] {
        &self.audit
    }
    fn log(&mut self, action: &str, target: &str, outcome: &str, detail: &str) {
        self.seq += 1;
        let mut entry = AuditEntry {
            seq: self.seq,
            unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            actor: self.actor.clone(),
            action: action.into(),
            target: target.into(),
            outcome: outcome.into(),
            detail: detail.into(),
            prev_hash: self
                .audit
                .last()
                .map(|e| e.hash.clone())
                .unwrap_or_else(|| "genesis".into()),
            hash: String::new(),
        };
        entry.hash = audit_hash(&entry);
        self.audit.push(entry);
    }

    /// Verify the hash chain: editing, deleting, or reordering an
    /// entry breaks it. (Tail truncation is only detectable against
    /// an externally anchored head hash; the log is in-memory until
    /// a host persists it.)
    pub fn verify_audit(&self) -> Result<(), String> {
        let mut prev = "genesis".to_string();
        for (i, e) in self.audit.iter().enumerate() {
            if e.seq != i as u64 + 1 {
                return Err(format!("audit seq gap at entry {}", i + 1));
            }
            if e.prev_hash != prev {
                return Err(format!("audit chain broken at seq {}", e.seq));
            }
            if audit_hash(e) != e.hash {
                return Err(format!("audit entry seq {} was modified", e.seq));
            }
            prev = e.hash.clone();
        }
        Ok(())
    }

    pub fn actions(&self) -> Vec<AgentAction> {
        vec![
            AgentAction {
                id: "firewall.list_rules",
                label: "List rules",
                permission: Permission::Read,
                needs_confirmation: false,
                destructive: false,
            },
            AgentAction {
                id: "firewall.get_rule",
                label: "Get one rule",
                permission: Permission::Read,
                needs_confirmation: false,
                destructive: false,
            },
            AgentAction {
                id: "firewall.status",
                label: "Firewall status",
                permission: Permission::Read,
                needs_confirmation: false,
                destructive: false,
            },
            AgentAction {
                id: "firewall.create_rule",
                label: "Create allow/block rule",
                permission: Permission::CreateRule,
                needs_confirmation: true,
                destructive: false,
            },
            AgentAction {
                id: "firewall.delete_rule",
                label: "Delete rule",
                permission: Permission::DeleteRule,
                needs_confirmation: true,
                destructive: true,
            },
            AgentAction {
                id: "firewall.set_enabled",
                label: "Turn firewall on/off",
                permission: Permission::ToggleFirewall,
                needs_confirmation: true,
                destructive: true,
            },
            AgentAction {
                id: "firewall.health",
                label: "Backend health + counts",
                permission: Permission::Read,
                needs_confirmation: false,
                destructive: false,
            },
            AgentAction {
                id: "firewall.analyze",
                label: "Exposure analysis",
                permission: Permission::Read,
                needs_confirmation: false,
                destructive: false,
            },
            AgentAction {
                id: "firewall.export_rules",
                label: "Export rules JSON",
                permission: Permission::Read,
                needs_confirmation: false,
                destructive: false,
            },
            AgentAction {
                id: "firewall.set_rule_enabled",
                label: "Enable/disable one rule",
                permission: Permission::ToggleFirewall,
                needs_confirmation: true,
                destructive: true,
            },
        ]
    }

    fn require_read(&mut self, action: &str) -> Result<(), String> {
        if self.has(Permission::Read) {
            Ok(())
        } else {
            self.log(action, "-", "denied", "missing firewall.read");
            Err("Permission denied: firewall.read not granted".into())
        }
    }

    pub fn list_rules<'a>(
        &mut self,
        snap: &'a Snapshot,
        query: &str,
    ) -> Result<Vec<&'a Rule>, String> {
        self.require_read("firewall.list_rules")?;
        let out = snap.search(query);
        self.log(
            "firewall.list_rules",
            query,
            "read",
            &format!("{} rules", out.len()),
        );
        Ok(out)
    }

    pub fn get_rule<'a>(
        &mut self,
        snap: &'a Snapshot,
        id: &str,
    ) -> Result<Option<&'a Rule>, String> {
        self.require_read("firewall.get_rule")?;
        let out = snap.get(id);
        self.log(
            "firewall.get_rule",
            id,
            "read",
            if out.is_some() { "found" } else { "not found" },
        );
        Ok(out)
    }

    pub fn status<'a>(&mut self, snap: &'a Snapshot) -> Result<&'a FirewallStatus, String> {
        self.require_read("firewall.status")?;
        self.log(
            "firewall.status",
            snap.status.backend.label(),
            "read",
            &snap.status.headline(),
        );
        Ok(&snap.status)
    }

    pub fn health(&mut self, snap: &Snapshot) -> Result<String, String> {
        self.require_read("firewall.health")?;
        let out = bundle::health_json(snap);
        self.log("firewall.health", snap.status.backend.label(), "read", &out);
        Ok(out)
    }
    pub fn analyze(&mut self, snap: &Snapshot) -> Result<Vec<String>, String> {
        self.require_read("firewall.analyze")?;
        let out = bundle::analyze(snap);
        self.log(
            "firewall.analyze",
            "-",
            "read",
            &format!("{} warnings", out.len()),
        );
        Ok(out)
    }
    pub fn export_rules(&mut self, snap: &Snapshot) -> Result<String, String> {
        self.require_read("firewall.export_rules")?;
        self.log(
            "firewall.export_rules",
            "-",
            "read",
            &format!("{} rules", snap.rules.len()),
        );
        Ok(bundle::export_rules_json(snap))
    }
    pub fn request_set_rule_enabled(
        &mut self,
        snap: &Snapshot,
        rule_id: &str,
        enabled: bool,
        confirmed: bool,
    ) -> Result<PlannedCommand, String> {
        self.gate(
            "firewall.set_rule_enabled",
            Permission::ToggleFirewall,
            rule_id,
            confirmed,
        )?;
        let Some(rule) = snap.get(rule_id) else {
            self.log(
                "firewall.set_rule_enabled",
                rule_id,
                "denied",
                "no such rule",
            );
            return Err(format!("no rule {rule_id}"));
        };
        match plan_set_rule_enabled(rule, enabled) {
            Ok(plan) => {
                self.log(
                    "firewall.set_rule_enabled",
                    rule_id,
                    "planned",
                    &plan.display(),
                );
                Ok(plan)
            }
            Err(e) => {
                self.log("firewall.set_rule_enabled", rule_id, "denied", &e);
                Err(e)
            }
        }
    }

    fn gate(
        &mut self,
        action: &str,
        permission: Permission,
        target: &str,
        confirmed: bool,
    ) -> Result<(), String> {
        if !self.has(permission) {
            self.log(
                action,
                target,
                "denied",
                &format!("missing {}", permission.label()),
            );
            return Err(format!(
                "Permission denied: {} not granted",
                permission.label()
            ));
        }
        if !confirmed {
            self.log(
                action,
                target,
                "needs-confirmation",
                "human confirmation not given",
            );
            return Err("Needs explicit human confirmation before this can run".into());
        }
        Ok(())
    }

    pub fn request_create(
        &mut self,
        snap: &Snapshot,
        rule: &Rule,
        confirmed: bool,
    ) -> Result<PlannedCommand, String> {
        self.gate(
            "firewall.create_rule",
            Permission::CreateRule,
            &rule.name,
            confirmed,
        )?;
        match plan_create(rule, snap.status.backend) {
            Ok(plan) => {
                self.log(
                    "firewall.create_rule",
                    &rule.name,
                    "planned",
                    &plan.display(),
                );
                Ok(plan)
            }
            Err(e) => {
                self.log("firewall.create_rule", &rule.name, "denied", &e);
                Err(e)
            }
        }
    }

    pub fn request_delete(
        &mut self,
        snap: &Snapshot,
        rule_id: &str,
        confirmed: bool,
    ) -> Result<PlannedCommand, String> {
        self.gate(
            "firewall.delete_rule",
            Permission::DeleteRule,
            rule_id,
            confirmed,
        )?;
        let Some(rule) = snap.get(rule_id) else {
            let e = format!("No rule with id '{rule_id}' (refresh first)");
            self.log("firewall.delete_rule", rule_id, "denied", &e);
            return Err(e);
        };
        match plan_delete(rule) {
            Ok(plan) => {
                self.log("firewall.delete_rule", rule_id, "planned", &plan.display());
                Ok(plan)
            }
            Err(e) => {
                self.log("firewall.delete_rule", rule_id, "denied", &e);
                Err(e)
            }
        }
    }

    pub fn request_set_enabled(
        &mut self,
        snap: &Snapshot,
        enabled: bool,
        confirmed: bool,
    ) -> Result<PlannedCommand, String> {
        self.gate(
            "firewall.set_enabled",
            Permission::ToggleFirewall,
            if enabled { "on" } else { "off" },
            confirmed,
        )?;
        match plan_set_enabled(snap.status.backend, enabled) {
            Ok(plan) => {
                self.log(
                    "firewall.set_enabled",
                    &plan.summary,
                    "planned",
                    &plan.display(),
                );
                Ok(plan)
            }
            Err(e) => {
                self.log("firewall.set_enabled", &e, "denied", &e);
                Err(e)
            }
        }
    }
}

// ---------------------------------------------------------------- JSON out

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn rule_to_json(r: &Rule) -> String {
    let ports = match r.ports {
        Some((a, b)) => format!("[{a},{b}]"),
        None => "null".into(),
    };
    let app = match &r.app {
        Some(a) => format!("\"{}\"", json_escape(a)),
        None => "null".into(),
    };
    let remote = match &r.remote {
        Some(a) => format!("\"{}\"", json_escape(a)),
        None => "null".into(),
    };
    format!(
        "{{\"id\":\"{}\",\"name\":\"{}\",\"enabled\":{},\"action\":\"{}\",\"direction\":\"{}\",\"protocol\":\"{}\",\"ports\":{},\"app\":{},\"remote\":{},\"profile\":\"{}\",\"backend\":\"{}\"}}",
        json_escape(&r.id),
        json_escape(&r.name),
        r.enabled,
        r.action.label(),
        r.direction.label(),
        r.protocol.label(),
        ports,
        app,
        remote,
        r.profile.label(),
        r.backend.label()
    )
}

pub fn snapshot_to_json(snap: &Snapshot) -> String {
    let rules: Vec<String> = snap.rules.iter().map(rule_to_json).collect();
    format!(
        "{{\"backend\":\"{}\",\"available\":{},\"enabled\":{},\"profile\":\"{}\",\"detail\":\"{}\",\"privileged\":{},\"rules\":[{}]}}",
        snap.status.backend.label(),
        snap.status.available,
        match snap.status.enabled {
            Some(b) => b.to_string(),
            None => "null".into(),
        },
        snap.status.profile.label(),
        json_escape(&snap.status.detail),
        snap.status.privileged,
        rules.join(",")
    )
}

// ---------------------------------------------------------------- CLI args

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeChoice {
    Light,
    Dark,
    Glass,
}

pub fn parse_theme(s: &str) -> Option<ThemeChoice> {
    match s.to_ascii_lowercase().as_str() {
        "light" => Some(ThemeChoice::Light),
        "dark" => Some(ThemeChoice::Dark),
        "glass" => Some(ThemeChoice::Glass),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub theme: Option<ThemeChoice>,
    pub render: Option<String>,
    pub once: bool,
    pub json: bool,
    pub demo: bool,
    pub help: bool,
    pub locale: Option<bundle::Locale>,
    pub log: Option<String>,
}

pub const HELP: &str = "\
Crabby Firewall — firewall status and rules on the Crabby UI engine

Usage: crabby-firewall [--theme light|dark|glass] [--render out.png]
                       [--once] [--json] [--demo] [--locale en|fr|de|es] [--log path]

  --theme <name>   Light, Dark or Glass (default: Glass)
  --render <path>  Render one frame headlessly to a PNG and exit
  --once           Print status + rules to stdout and exit
  --json           With --once: machine-readable snapshot
  --demo           Use clearly-labelled demo rules (screenshots)
  --locale <code>  UI language en/fr/de/es (chrome strings)
  --log <path>     With --once: parse a ufw/kernel log file and summarise it (read-only)
  --help           This text

In the window: type to search, Up/Down select, N new rule,
Delete removes the selected rule (asks first, shows the exact
command), F5 refresh. Mutations always confirm + need root/admin.
";

pub fn parse_args<I: Iterator<Item = String>>(mut it: I) -> Result<Args, String> {
    let mut a = Args::default();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--help" | "-h" => a.help = true,
            "--once" => a.once = true,
            "--json" => a.json = true,
            "--demo" => a.demo = true,
            "--locale" => {
                let v = it.next().ok_or("--locale needs en|fr|de|es")?;
                a.locale = Some(bundle::Locale::parse(&v).ok_or(format!("unknown locale '{v}'"))?);
            }
            "--log" => {
                a.log = Some(it.next().ok_or("--log needs a path")?);
            }
            "--theme" => {
                let v = it.next().ok_or("--theme needs light|dark|glass")?;
                a.theme = Some(parse_theme(&v).ok_or(format!("unknown theme '{v}'"))?);
            }
            "--render" => {
                a.render = Some(it.next().ok_or("--render needs a .png path")?);
            }
            other if other.starts_with("--theme=") => {
                let v = &other["--theme=".len()..];
                a.theme = Some(parse_theme(v).ok_or(format!("unknown theme '{v}'"))?);
            }
            other if other.starts_with("--locale=") => {
                let v = &other["--locale=".len()..];
                a.locale = Some(bundle::Locale::parse(v).ok_or(format!("unknown locale '{v}'"))?);
            }
            other if other.starts_with("--log=") => {
                a.log = Some(other["--log=".len()..].to_string());
            }
            other if other.starts_with("--render=") => {
                a.render = Some(other["--render=".len()..].to_string());
            }
            other => return Err(format!("unknown argument '{other}' (try --help)")),
        }
    }
    Ok(a)
}

// ---------------------------------------------------------------- PNG out
// Stored-block zlib PNG: valid everywhere, zero dependencies. Larger
// than a compressed PNG; fine for screenshots (marketing copies are
// recompressed). Same ARGB framebuffer convention as the other apps.

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65_521;
        b %= 65_521;
    }
    (b << 16) | a
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(kind);
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

pub fn encode_png_argb(pixels: &[u32], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut raw = Vec::with_capacity(h * (1 + w * 3));
    for y in 0..h {
        raw.push(0); // filter: none
        for x in 0..w {
            let px = pixels.get(y * w + x).copied().unwrap_or(0xff00_0000);
            raw.push(((px >> 16) & 0xff) as u8);
            raw.push(((px >> 8) & 0xff) as u8);
            raw.push((px & 0xff) as u8);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65_535).peekable();
    while let Some(chunk) = chunks.next() {
        zlib.push(if chunks.peek().is_none() { 1 } else { 0 });
        let len = chunk.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    png_chunk(&mut png, b"IHDR", &ihdr);
    png_chunk(&mut png, b"IDAT", &zlib);
    png_chunk(&mut png, b"IEND", &[]);
    png
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    const UFW: &str = "\
Status: active
Logging: on (low)
Default: deny (incoming), allow (outgoing), disabled (routed)
New profiles: skip

     To                         Action      From
     --                         ------      ----
[ 1] 22/tcp                     LIMIT IN    Anywhere
[ 2] 80,443/tcp                 ALLOW IN    Anywhere
[ 3] 8080                       DENY IN     192.168.1.0/24
[ 4] OpenSSH                    ALLOW IN    Anywhere
[ 5] Anywhere                   ALLOW OUT   10.0.0.5
[ 6] 6000:6007/udp              ALLOW IN    Anywhere
";

    #[test]
    fn ufw_parses_status_defaults_and_rules() {
        let snap = parse_ufw_status(UFW);
        assert_eq!(snap.status.enabled, Some(true));
        assert_eq!(snap.status.default_inbound, Some(Action::Block));
        assert_eq!(snap.status.default_outbound, Some(Action::Allow));
        assert_eq!(snap.rules.len(), 6);
        let ssh = &snap.rules[0];
        assert_eq!(ssh.action, Action::Limit);
        assert_eq!(ssh.ports, Some((22, 22)));
        assert_eq!(ssh.protocol, Protocol::Tcp);
        assert_eq!(ssh.number, Some(1));
        assert_eq!(snap.rules[2].remote.as_deref(), Some("192.168.1.0/24"));
        assert_eq!(snap.rules[3].app.as_deref(), Some("OpenSSH"));
        assert_eq!(snap.rules[4].direction, Direction::Outbound);
        assert_eq!(snap.rules[5].ports, Some((6000, 6007)));
        assert_eq!(snap.rules[5].protocol, Protocol::Udp);
    }

    #[test]
    fn ufw_inactive_and_garbage() {
        let snap = parse_ufw_status("Status: inactive\n");
        assert_eq!(snap.status.enabled, Some(false));
        assert!(snap.rules.is_empty());
        let snap = parse_ufw_status("not ufw output at all\n[ x] junk\n");
        assert!(snap.rules.is_empty());
    }

    const NFT: &str = "\
table inet filter {
\tchain input {
\t\ttype filter hook input priority 0; policy drop;
\t\tct state established,related accept
\t\ttcp dport 22 accept comment \"ssh\" # handle 7
\t\ttcp dport { 80, 443 } accept comment \"web\"
\t\tip saddr 10.0.0.0/8 tcp dport 5432 drop
\t\tudp dport 53 accept
\t}
\tchain output {
\t\ttype filter hook output priority 0; policy accept;
\t\ttcp dport 443 accept
\t}
}
";

    #[test]
    fn nft_parses_policies_ports_handles() {
        let snap = parse_nft_ruleset(NFT);
        assert_eq!(snap.status.default_inbound, Some(Action::Block));
        assert_eq!(snap.status.default_outbound, Some(Action::Allow));
        let ssh = snap.rules.iter().find(|r| r.name == "ssh").unwrap();
        assert_eq!(ssh.ports, Some((22, 22)));
        assert_eq!(ssh.handle, Some(7));
        let web = snap.rules.iter().find(|r| r.name == "web").unwrap();
        assert_eq!(web.ports, Some((80, 443)));
        let db = snap
            .rules
            .iter()
            .find(|r| r.ports == Some((5432, 5432)))
            .unwrap();
        assert_eq!(db.action, Action::Block);
        assert_eq!(db.remote.as_deref(), Some("10.0.0.0/8"));
        let out = snap
            .rules
            .iter()
            .find(|r| r.direction == Direction::Outbound)
            .unwrap();
        assert_eq!(out.ports, Some((443, 443)));
    }

    const IPT: &str = "\
-P INPUT DROP
-P FORWARD DROP
-P OUTPUT ACCEPT
-A INPUT -i lo -j ACCEPT
-A INPUT -p tcp -m tcp --dport 22 -j ACCEPT
-A INPUT -s 10.0.0.0/8 -p tcp --dport 5432 -j DROP -m comment --comment \"db\"
-A OUTPUT -p udp --dport 53 -j ACCEPT
";

    #[test]
    fn iptables_parses_policies_and_rules() {
        let snap = parse_iptables_s(IPT);
        assert_eq!(snap.status.default_inbound, Some(Action::Block));
        assert_eq!(snap.status.default_outbound, Some(Action::Allow));
        assert_eq!(snap.rules.len(), 4);
        assert_eq!(snap.rules[1].ports, Some((22, 22)));
        assert_eq!(snap.rules[2].name, "db");
        assert_eq!(snap.rules[2].remote.as_deref(), Some("10.0.0.0/8"));
        assert_eq!(snap.rules[3].direction, Direction::Outbound);
    }

    #[test]
    fn pf_and_netsh_parsers() {
        let snap = parse_pf_rules(
            "pass in proto tcp from any to any port 22\nblock drop in proto udp from 10.0.0.0/8 to any port 53\n",
        );
        assert_eq!(snap.rules.len(), 2);
        assert_eq!(snap.rules[0].action, Action::Allow);
        assert_eq!(snap.rules[1].action, Action::Block);
        assert_eq!(snap.rules[1].ports, Some((53, 53)));

        let rule = parse_netsh_rule(
            "Rule Name:                            Crabby: Web\nEnabled:                              Yes\nDirection:                            In\nProfiles:                             Private\nAction:                               Allow\nProtocol:                             TCP\nLocalPort:                            8080\nProgram:                              Any\nRemoteIP:                             Any\n",
        )
        .unwrap();
        assert_eq!(rule.name, "Crabby: Web");
        assert_eq!(rule.profile, Profile::Home);
        assert_eq!(rule.ports, Some((8080, 8080)));
        assert!(rule.app.is_none());
    }

    #[test]
    fn validation_catches_bad_rules() {
        let ok = Rule::new_port(
            "Web",
            Action::Allow,
            Direction::Inbound,
            Protocol::Tcp,
            (8080, 8080),
            Profile::Home,
            Backend::Ufw,
        );
        assert!(ok.validate().is_ok());

        let mut bad = ok.clone();
        bad.name = "x; rm -rf /".into();
        assert!(bad.validate().is_err());
        bad = ok.clone();
        bad.ports = Some((0, 0));
        assert!(bad.validate().is_err());
        bad = ok.clone();
        bad.ports = Some((9000, 8000));
        assert!(bad.validate().is_err());
        bad = ok.clone();
        bad.remote = Some("999.1.1.1/99".into());
        assert!(bad.validate().is_err());
        bad = ok.clone();
        bad.app = Some("/usr/bin/app".into());
        assert!(bad.validate().is_err(), "port+app both set");
        bad = ok.clone();
        bad.ports = None;
        assert!(bad.validate().is_err(), "neither port nor app");
        assert!(valid_remote("192.168.1.0/24"));
        assert!(valid_remote("::1/128"));
        assert!(!valid_remote("10.0.0.0/33"));
        assert!(!valid_remote("example.com"));
    }

    #[test]
    fn warnings_flag_lockout_and_exposure() {
        let ssh_block = Rule::new_port(
            "No ssh",
            Action::Block,
            Direction::Inbound,
            Protocol::Tcp,
            (22, 22),
            Profile::All,
            Backend::Ufw,
        );
        assert!(ssh_block
            .warnings()
            .iter()
            .any(|w| w.contains("lock yourself out")));
        let rdp = Rule::new_port(
            "RDP",
            Action::Allow,
            Direction::Inbound,
            Protocol::Tcp,
            (3389, 3389),
            Profile::Public,
            Backend::Ufw,
        );
        assert_eq!(rdp.warnings().len(), 2);
        let scoped = {
            let mut r = rdp.clone();
            r.remote = Some("10.0.0.0/8".into());
            r.profile = Profile::Home;
            r
        };
        assert!(scoped.warnings().is_empty());
    }

    #[test]
    fn plans_are_exact_argv_per_backend() {
        let rule = Rule::new_port(
            "Web dev",
            Action::Allow,
            Direction::Inbound,
            Protocol::Tcp,
            (8080, 8080),
            Profile::Home,
            Backend::Ufw,
        );
        let plan = plan_create(&rule, Backend::Ufw).unwrap();
        assert_eq!(
            plan.display(),
            "ufw allow in 8080/tcp comment \"crabby: Web dev\""
        );
        assert!(plan.requires_privilege);

        let plan = plan_create(&rule, Backend::Nftables).unwrap();
        assert_eq!(plan.program, "nft");
        assert!(plan
            .args()
            .last()
            .unwrap()
            .contains("tcp dport 8080 accept"));

        let plan = plan_create(&rule, Backend::Iptables).unwrap();
        assert!(plan
            .display()
            .contains("-A INPUT -p tcp --dport 8080 -j ACCEPT"));

        let app = Rule::new_app(
            "Editor",
            Action::Block,
            Direction::Outbound,
            "C:\\Apps\\editor.exe",
            Profile::Public,
            Backend::WindowsDefender,
        );
        let plan = plan_create(&app, Backend::WindowsDefender).unwrap();
        assert!(plan.display().contains("program=C:\\Apps\\editor.exe"));
        assert!(plan.display().contains("profile=public"));
        // App rules are honestly refused where the backend cannot do them.
        assert!(plan_create(&app, Backend::Ufw).is_err());
        assert!(plan_create(&app, Backend::Nftables).is_err());
        assert!(plan_create(&rule, Backend::MacPf).is_err());
        assert!(plan_create(&rule, Backend::None).is_err());
    }

    #[test]
    fn delete_plans_need_exact_identity() {
        let snap = parse_ufw_status(UFW);
        let plan = plan_delete(&snap.rules[0]).unwrap();
        assert_eq!(plan.display(), "ufw --force delete 1");
        assert!(plan.destructive);

        let snap = parse_nft_ruleset(NFT);
        let ssh = snap.rules.iter().find(|r| r.name == "ssh").unwrap();
        assert_eq!(
            plan_delete(ssh).unwrap().display(),
            "nft delete rule inet filter input handle 7"
        );
        let web = snap.rules.iter().find(|r| r.name == "web").unwrap();
        assert!(plan_delete(web).is_err(), "no handle, no delete");

        let snap = parse_iptables_s(IPT);
        let plan = plan_delete(&snap.rules[1]).unwrap();
        assert!(plan.display().starts_with("iptables -D INPUT"));
    }

    #[test]
    fn execute_refuses_without_confirmation() {
        // PlannedCommand is sealed: only planners construct one, so an
        // agent/host cannot hand execute_plan an arbitrary program.
        let snap = demo_snapshot();
        let rule = Rule::new_port(
            "Web",
            Action::Allow,
            Direction::Inbound,
            Protocol::Tcp,
            (8080, 8080),
            Profile::Home,
            Backend::Ufw,
        );
        let plan = plan_create(&rule, snap.status.backend).unwrap();
        assert_eq!(plan.program(), "ufw");
        assert!(execute_plan(&plan, false).is_err());
    }

    #[test]
    fn search_matches_terms() {
        let snap = demo_snapshot();
        assert_eq!(snap.search("").len(), snap.rules.len());
        assert!(snap.search("ssh").iter().any(|r| r.name == "SSH"));
        assert!(snap
            .search("allow tcp")
            .iter()
            .all(|r| r.action == Action::Allow));
        assert!(snap.search("nonexistent-thing").is_empty());
        assert_eq!(snap.counts().0, snap.rules.len());
    }

    #[test]
    fn agent_permissions_confirmation_and_audit() {
        let snap = demo_snapshot();
        let rule = Rule::new_port(
            "Web",
            Action::Allow,
            Direction::Inbound,
            Protocol::Tcp,
            (8080, 8080),
            Profile::Home,
            Backend::Ufw,
        );

        // Read-only agent: can list, cannot create even with confirmation.
        let mut ro = AgentSession::read_only("agent-ro");
        assert!(ro.list_rules(&snap, "").is_ok());
        assert!(ro.request_create(&snap, &rule, true).is_err());

        // Writer without confirmation: refused, audited.
        let mut w = AgentSession::new(
            "agent-w",
            [
                Permission::Read,
                Permission::CreateRule,
                Permission::DeleteRule,
            ],
        );
        assert!(w.request_create(&snap, &rule, false).is_err());
        let plan = w.request_create(&snap, &rule, true).unwrap();
        assert_eq!(plan.program(), "ufw");
        let id = snap.rules[0].id.clone();
        assert!(
            w.request_delete(&snap, &id, true).is_err(),
            "demo rule has no ufw number"
        );
        assert!(
            w.request_set_enabled(&snap, false, true).is_err(),
            "no toggle permission"
        );

        let outcomes: Vec<&str> = w.audit_log().iter().map(|e| e.outcome.as_str()).collect();
        assert_eq!(
            outcomes,
            vec!["needs-confirmation", "planned", "denied", "denied"]
        );
        assert!(w.audit_log().iter().all(|e| e.actor == "agent-w"));
        assert_eq!(w.actions().len(), 10);
        // Hash chain verifies; a missing-rule delete is audited too.
        assert!(w.verify_audit().is_ok());
        assert!(w.request_delete(&snap, "no-such-rule", true).is_err());
        let last = w.audit_log().last().unwrap();
        assert_eq!(last.outcome, "denied");
        assert!(last.detail.contains("No rule with id"));
        assert!(w.verify_audit().is_ok());
        let mut tampered = AgentSession::read_only("agent-x");
        tampered.audit = w.audit_log().to_vec();
        tampered.audit[0].detail = "edited".into();
        assert!(tampered.verify_audit().is_err());
    }

    #[test]
    fn json_and_args() {
        let snap = demo_snapshot();
        let json = snapshot_to_json(&snap);
        assert!(json.starts_with("{\"backend\":\"ufw\""));
        assert!(json.contains("\"name\":\"SSH\""));
        let a = parse_args(
            ["--theme", "dark", "--once", "--json"]
                .into_iter()
                .map(String::from),
        )
        .unwrap();
        assert_eq!(a.theme, Some(ThemeChoice::Dark));
        assert!(a.once && a.json);
        assert!(parse_args(["--nope"].into_iter().map(String::from)).is_err());
        let png = encode_png_argb(&[0xffff_0000, 0xff00_ff00], 2, 1);
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    }

    #[test]
    fn detect_is_honest_on_this_machine() {
        // Whatever this machine has, the snapshot must explain itself
        // and never invent rules for an unavailable backend.
        let snap = detect_snapshot();
        assert!(!snap.status.detail.is_empty());
        if !snap.status.available {
            assert!(snap.rules.is_empty());
            assert!(!snap.warnings.is_empty());
        }
    }
    #[test]
    fn bundle_token_rule_toggle_and_agent_verbs() {
        let snap = demo_snapshot();
        let rule = snap.rules[0].clone();
        // ufw has no in-place toggle: honest refusal.
        assert!(plan_set_rule_enabled(&rule, false)
            .unwrap_err()
            .contains("no in-place"));
        let mut win = rule.clone();
        win.backend = Backend::WindowsDefender;
        let plan = plan_set_rule_enabled(&win, false).unwrap();
        assert!(plan.display().contains("new enable=no"));
        assert!(plan.args.iter().any(|a| a == "new") && plan.args.iter().any(|a| a == "enable=no"));
        let tok = confirmation_token(&plan);
        assert!(execute_plan_with_token(&plan, "wrong").is_err());
        assert_ne!(
            tok,
            confirmation_token(&plan_set_rule_enabled(&win, true).unwrap())
        );
        let mut ro = AgentSession::read_only("agent-x");
        assert!(ro.health(&snap).unwrap().contains("\"available\":true"));
        assert!(ro.export_rules(&snap).unwrap().contains("rules"));
        let _ = ro.analyze(&snap).unwrap();
        assert!(ro.actions().iter().any(|a| a.id == "firewall.health"));
        assert!(ro
            .request_set_rule_enabled(&snap, &rule.id, false, true)
            .is_err()); // no permission
        let a = parse_args(
            ["--locale=fr", "--log", "/tmp/x.log"]
                .into_iter()
                .map(String::from),
        )
        .unwrap();
        assert_eq!(a.locale, Some(bundle::Locale::Fr));
        assert_eq!(a.log.as_deref(), Some("/tmp/x.log"));
    }
}
