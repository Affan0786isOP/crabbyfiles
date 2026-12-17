//! Whole-vertical bundle completion: i18n, preferences + audit
//! persistence, firewall log parsing, accessibility semantics, and
//! read-only agent health/analysis/export helpers.
//!
//! Honesty: nothing here enforces anything. Log parsing only reads
//! text the caller supplies (or a file the caller names); persistence
//! only writes Crabby's own prefs/audit files; analysis is pure.

use crate::{Action, AuditEntry, Direction, Profile, Rule, Snapshot};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Read a whole text file with a hard size cap (hostile/oversized
/// files are refused by name instead of being loaded unbounded).
pub fn read_text_bounded(path: &Path, cap: u64) -> Result<String, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    f.take(cap + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() as u64 > cap {
        return Err(format!("{} exceeds {cap} byte limit", path.display()));
    }
    String::from_utf8(buf).map_err(|_| format!("{} is not valid UTF-8", path.display()))
}

/// Atomic save: unique `create_new` temp (never follows a planted
/// symlink at a predictable name), 0600 on Unix, fsync, rename over.
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "crabby-firewall".into());
    for _ in 0..16 {
        let tmp = path.with_file_name(format!(
            "{name}.tmp-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&tmp) {
            Ok(mut f) => {
                let r = f
                    .write_all(text.as_bytes())
                    .and_then(|_| f.sync_all())
                    .and_then(|_| std::fs::rename(&tmp, path));
                if r.is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
                return r.map_err(|e| e.to_string());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("could not create a unique temp file".into())
}

// ------------------------------------------------------------------ i18n
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    En,
    Fr,
    De,
    Es,
}
impl Locale {
    pub fn parse(s: &str) -> Option<Locale> {
        match s.to_ascii_lowercase().split(['-', '_']).next()? {
            "en" => Some(Locale::En),
            "fr" => Some(Locale::Fr),
            "de" => Some(Locale::De),
            "es" => Some(Locale::Es),
            _ => None,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::Fr => "fr",
            Locale::De => "de",
            Locale::Es => "es",
        }
    }
    pub fn from_env() -> Locale {
        for k in ["CRABBY_FW_LOCALE", "LANG"] {
            if let Ok(v) = std::env::var(k) {
                if let Some(l) = Locale::parse(&v) {
                    return l;
                }
            }
        }
        Locale::En
    }
}
/// Chrome/status strings. Rule/backend raw text stays untranslated.
pub fn t(locale: Locale, key: &str) -> &'static str {
    let (en, fr, de, es) = match key {
        "title" => ("Firewall", "Pare-feu", "Firewall", "Cortafuegos"),
        "refresh" => ("Refresh", "Actualiser", "Aktualisieren", "Actualizar"),
        "new_rule" => ("New rule", "Nouvelle règle", "Neue Regel", "Nueva regla"),
        "delete_rule" => (
            "Delete rule",
            "Supprimer la règle",
            "Regel löschen",
            "Eliminar regla",
        ),
        "search" => (
            "Search rules",
            "Rechercher des règles",
            "Regeln suchen",
            "Buscar reglas",
        ),
        "allow" => ("Allow", "Autoriser", "Zulassen", "Permitir"),
        "block" => ("Block", "Bloquer", "Blockieren", "Bloquear"),
        "inbound" => ("Inbound", "Entrant", "Eingehend", "Entrante"),
        "outbound" => ("Outbound", "Sortant", "Ausgehend", "Saliente"),
        "home" => ("Home", "Domicile", "Zuhause", "Hogar"),
        "public" => ("Public", "Public", "Öffentlich", "Público"),
        "all" => ("All", "Tous", "Alle", "Todos"),
        "on" => ("On", "Activé", "Ein", "Activado"),
        "off" => ("Off", "Désactivé", "Aus", "Desactivado"),
        "unavailable" => (
            "Firewall unavailable",
            "Pare-feu indisponible",
            "Firewall nicht verfügbar",
            "Cortafuegos no disponible",
        ),
        "no_rules" => (
            "No rules match",
            "Aucune règle",
            "Keine Regeln",
            "Sin reglas",
        ),
        "confirm" => ("Confirm", "Confirmer", "Bestätigen", "Confirmar"),
        "cancel" => ("Cancel", "Annuler", "Abbrechen", "Cancelar"),
        "demo" => (
            "Demo data — changes disabled",
            "Données démo — modifications désactivées",
            "Demodaten — Änderungen deaktiviert",
            "Datos de demostración — cambios desactivados",
        ),
        _ => return key_static(key),
    };
    match locale {
        Locale::En => en,
        Locale::Fr => fr,
        Locale::De => de,
        Locale::Es => es,
    }
}
fn key_static(k: &str) -> &'static str {
    match k {
        _ => "?",
    }
}
pub fn action_label(l: Locale, a: Action) -> &'static str {
    match a {
        Action::Allow => t(l, "allow"),
        Action::Block => t(l, "block"),
        _ => a.label(),
    }
}
pub fn direction_label(l: Locale, d: Direction) -> &'static str {
    match d {
        Direction::Inbound => t(l, "inbound"),
        Direction::Outbound => t(l, "outbound"),
        _ => d.label(),
    }
}
pub fn profile_label(l: Locale, p: Profile) -> &'static str {
    match p {
        Profile::All => t(l, "all"),
        Profile::Home => t(l, "home"),
        Profile::Public => t(l, "public"),
    }
}

// ------------------------------------------------------------ preferences
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub theme: String,
    pub profile: Profile,
    pub locale: Locale,
}
impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: "glass".into(),
            profile: Profile::All,
            locale: Locale::En,
        }
    }
}
impl Prefs {
    pub fn to_text(&self) -> String {
        format!(
            "theme={}\nprofile={}\nlocale={}\n",
            self.theme,
            match self.profile {
                Profile::All => "all",
                Profile::Home => "home",
                Profile::Public => "public",
            },
            self.locale.code()
        )
    }
    pub fn from_text(s: &str) -> Prefs {
        let mut p = Prefs::default();
        for line in s.lines() {
            if let Some((k, v)) = line.split_once('=') {
                match (k.trim(), v.trim()) {
                    ("theme", v @ ("light" | "dark" | "glass")) => p.theme = v.into(),
                    ("profile", "home") => p.profile = Profile::Home,
                    ("profile", "public") => p.profile = Profile::Public,
                    ("profile", "all") => p.profile = Profile::All,
                    ("locale", v) => {
                        if let Some(l) = Locale::parse(v) {
                            p.locale = l;
                        }
                    }
                    _ => {}
                }
            }
        }
        p
    }
    pub fn path() -> Option<PathBuf> {
        if let Ok(p) = std::env::var("CRABBY_FW_PREFS") {
            return Some(PathBuf::from(p));
        }
        let base = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".config"))
            })?;
        Some(base.join("crabby-firewall").join("prefs.txt"))
    }
    pub fn load() -> Prefs {
        Self::path()
            .and_then(|p| read_text_bounded(&p, 64 * 1024).ok())
            .map(|s| Prefs::from_text(&s))
            .unwrap_or_default()
    }
    /// Atomic save (unique tmp + fsync + rename, 0600 on Unix);
    /// never touches firewall state.
    pub fn save(&self) -> Result<PathBuf, String> {
        let path = Self::path().ok_or("no config directory")?;
        write_atomic(&path, &self.to_text())?;
        Ok(path)
    }
}

// ------------------------------------------------------- audit persistence
fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}
fn unesc(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(o) => {
                    out.push('\\');
                    out.push(o);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}
pub fn audit_to_text(entries: &[AuditEntry]) -> String {
    entries
        .iter()
        .map(|e| {
            [
                e.seq.to_string(),
                e.unix.to_string(),
                esc(&e.actor),
                esc(&e.action),
                esc(&e.target),
                esc(&e.outcome),
                esc(&e.detail),
                e.prev_hash.clone(),
                e.hash.clone(),
            ]
            .join("\t")
        })
        .collect::<Vec<_>>()
        .join("\n")
}
pub fn audit_from_text(s: &str) -> Result<Vec<AuditEntry>, String> {
    let mut out = Vec::new();
    for (i, line) in s.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 9 {
            return Err(format!("audit line {}: {} fields, want 9", i + 1, f.len()));
        }
        out.push(AuditEntry {
            seq: f[0].parse().map_err(|_| "bad seq")?,
            unix: f[1].parse().map_err(|_| "bad unix")?,
            actor: unesc(f[2]),
            action: unesc(f[3]),
            target: unesc(f[4]),
            outcome: unesc(f[5]),
            detail: unesc(f[6]),
            prev_hash: f[7].into(),
            hash: f[8].into(),
        });
    }
    Ok(out)
}
pub fn save_audit(path: &Path, entries: &[AuditEntry]) -> Result<(), String> {
    write_atomic(path, &audit_to_text(entries))
}
/// Load and verify the hash chain (seq from 1, prev-hash linkage,
/// recomputed entry hashes): a tampered, reordered, or mid-log-
/// truncated file is refused instead of silently trusted. Tail
/// truncation still needs an externally anchored head hash.
pub fn load_audit(path: &Path) -> Result<Vec<AuditEntry>, String> {
    let entries = audit_from_text(&read_text_bounded(path, 16 * 1024 * 1024)?)?;
    let mut prev = "genesis".to_string();
    for (i, e) in entries.iter().enumerate() {
        if e.seq != i as u64 + 1 {
            return Err(format!("audit seq gap at entry {}", i + 1));
        }
        if e.prev_hash != prev {
            return Err(format!("audit chain broken at seq {}", e.seq));
        }
        if crate::audit_hash(e) != e.hash {
            return Err(format!("audit entry seq {} was modified", e.seq));
        }
        prev = e.hash.clone();
    }
    Ok(entries)
}

// ---------------------------------------------------------------- log view
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEvent {
    pub action: String,
    pub direction: String,
    pub src: Option<String>,
    pub dst: Option<String>,
    pub proto: Option<String>,
    pub spt: Option<u16>,
    pub dpt: Option<u16>,
    pub raw: String,
}
/// Parse ufw/kernel-style lines (`[UFW BLOCK] IN=... SRC=.. DST=..
/// PROTO=TCP SPT=.. DPT=..`) and plain `BLOCK IN ...` lines. Lines
/// that do not look like firewall log events are skipped, never
/// invented. This reads text only; it does not tail any system log.
pub const MAX_LOG_EVENTS: usize = 100_000;
pub fn parse_log(text: &str) -> Vec<LogEvent> {
    let mut out = Vec::new();
    for line in text.lines() {
        if out.len() >= MAX_LOG_EVENTS {
            break;
        }
        let up = line.to_ascii_uppercase();
        let action = ["BLOCK", "ALLOW", "DENY", "LIMIT", "LOG"].iter().find(|a| {
            up.contains(&format!("[UFW {a}]")) || up.split_whitespace().any(|w| w == **a)
        });
        let Some(action) = action else { continue };
        if !up.contains("SRC=") && !up.contains("[UFW") && !up.contains("DPT=") {
            continue;
        }
        let field = |k: &str| {
            line.split_whitespace()
                .find_map(|w| w.strip_prefix(k))
                .map(|v| v.to_string())
        };
        // ufw lines carry both IN= and OUT= (one empty): direction is
        // whichever interface field is non-empty, not mere presence.
        let nonempty = |k: &str| field(k).map(|v| !v.is_empty()).unwrap_or(false);
        let direction = if nonempty("IN=") || up.contains(" IN ") {
            "inbound"
        } else if nonempty("OUT=") || up.contains(" OUT ") {
            "outbound"
        } else {
            "unknown"
        };
        let mut raw_end = line.len().min(1024);
        while !line.is_char_boundary(raw_end) {
            raw_end -= 1;
        }
        out.push(LogEvent {
            action: action.to_string(),
            direction: direction.into(),
            src: field("SRC="),
            dst: field("DST="),
            proto: field("PROTO="),
            spt: field("SPT=").and_then(|v| v.parse().ok()),
            dpt: field("DPT=").and_then(|v| v.parse().ok()),
            raw: line[..raw_end].to_string(),
        });
    }
    out
}
pub fn log_summary(events: &[LogEvent]) -> String {
    let blocked = events
        .iter()
        .filter(|e| e.action == "BLOCK" || e.action == "DENY")
        .count();
    format!("{} events, {} blocked/denied", events.len(), blocked)
}

// ------------------------------------------------------------- a11y model
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct A11yNode {
    pub role: &'static str,
    pub label: String,
    pub state: String,
}
/// Semantic tree a screen-reader bridge can consume; labels include
/// action/direction/target/profile so rows are not colour-only.
pub fn a11y_tree(snap: &Snapshot, locale: Locale, selected: Option<&str>) -> Vec<A11yNode> {
    let mut v = vec![
        A11yNode {
            role: "heading",
            label: t(locale, "title").into(),
            state: snap.status.headline(),
        },
        A11yNode {
            role: "button",
            label: t(locale, "refresh").into(),
            state: String::new(),
        },
        A11yNode {
            role: "searchbox",
            label: t(locale, "search").into(),
            state: String::new(),
        },
        A11yNode {
            role: "button",
            label: t(locale, "new_rule").into(),
            state: String::new(),
        },
        A11yNode {
            role: "button",
            label: t(locale, "delete_rule").into(),
            state: if selected.is_some() {
                "enabled".into()
            } else {
                "disabled: no rule selected".into()
            },
        },
    ];
    if !snap.status.available {
        v.push(A11yNode {
            role: "alert",
            label: t(locale, "unavailable").into(),
            state: snap.status.detail.clone(),
        });
    }
    for r in &snap.rules {
        v.push(A11yNode {
            role: "row",
            label: rule_a11y_label(r, locale),
            state: if Some(r.id.as_str()) == selected {
                "selected".into()
            } else if r.enabled {
                "enabled".into()
            } else {
                "disabled".into()
            },
        });
    }
    v
}
pub fn rule_a11y_label(r: &Rule, locale: Locale) -> String {
    format!(
        "{}: {} {} {}, profile {}",
        r.name,
        action_label(locale, r.action),
        direction_label(locale, r.direction),
        r.target_label(),
        profile_label(locale, r.profile)
    )
}
pub fn announcement(snap: &Snapshot, locale: Locale) -> String {
    if !snap.status.available {
        return format!("{}: {}", t(locale, "unavailable"), snap.status.detail);
    }
    format!("{}; {} rules", snap.status.headline(), snap.rules.len())
}

// ------------------------------------------------------ agent read helpers
pub fn health_json(snap: &Snapshot) -> String {
    let (total, allow, block) = snap.counts();
    let other = total - allow - block;
    format!("{{\"backend\":\"{}\",\"available\":{},\"enabled\":{},\"rules\":{},\"allow\":{},\"block\":{},\"other\":{},\"privileged\":{}}}",
        snap.status.backend.label(), snap.status.available,
        snap.status.enabled.map(|b| b.to_string()).unwrap_or_else(|| "null".into()),
        snap.rules.len(), allow, block, other, snap.status.privileged)
}
/// Exposure warnings across the whole set (pure analysis).
pub fn analyze(snap: &Snapshot) -> Vec<String> {
    let mut out = Vec::new();
    if snap.status.available && snap.status.enabled == Some(false) {
        out.push("firewall is OFF while rules exist; rules are not being enforced".into());
    }
    if !snap.status.available {
        out.push(format!("backend unavailable: {}", snap.status.detail));
    }
    for r in &snap.rules {
        for w in r.warnings() {
            out.push(format!("{}: {w}", r.name));
        }
    }
    out
}
pub fn export_rules_json(snap: &Snapshot) -> String {
    crate::snapshot_to_json(snap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo_snapshot, Backend, Protocol};
    #[test]
    fn prefs_roundtrip_and_garbage() {
        let p = Prefs {
            theme: "dark".into(),
            profile: Profile::Public,
            locale: Locale::Fr,
        };
        assert_eq!(Prefs::from_text(&p.to_text()), p);
        assert_eq!(
            Prefs::from_text("junk\ntheme=evil\nlocale=xx"),
            Prefs::default()
        );
    }
    #[test]
    fn i18n_labels() {
        assert_eq!(t(Locale::Fr, "new_rule"), "Nouvelle règle");
        assert_eq!(Locale::parse("de-DE"), Some(Locale::De));
        assert_eq!(Locale::parse("xx"), None);
    }
    #[test]
    fn log_parse_ufw_and_skip_junk() {
        let ev = parse_log("Jan 1 host kernel: [UFW BLOCK] IN=eth0 OUT= SRC=1.2.3.4 DST=5.6.7.8 PROTO=TCP SPT=1111 DPT=22\nhello world\nrandom BLOCK party\n");
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].dpt, Some(22));
        assert_eq!(ev[0].direction, "inbound");
        assert!(log_summary(&ev).contains("1 blocked"));
    }
    #[test]
    fn a11y_and_health_demo() {
        let snap = demo_snapshot();
        let tree = a11y_tree(&snap, Locale::Es, snap.rules.first().map(|r| r.id.as_str()));
        assert!(tree
            .iter()
            .any(|n| n.role == "row" && n.state == "selected"));
        assert!(health_json(&snap).contains("\"rules\":"));
        assert!(export_rules_json(&snap).contains("rules"));
        let _ = analyze(&snap);
    }
    #[test]
    fn log_parse_outbound_and_caps() {
        // Real ufw outbound shape: IN= present but empty.
        let ev = parse_log(
            "[UFW BLOCK] IN= OUT=eth0 SRC=10.0.0.2 DST=8.8.8.8 PROTO=UDP SPT=5353 DPT=53\n",
        );
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].direction, "outbound");
        let many =
            "[UFW BLOCK] IN=eth0 SRC=1.1.1.1 DST=2.2.2.2 DPT=22\n".repeat(MAX_LOG_EVENTS + 5);
        assert_eq!(parse_log(&many).len(), MAX_LOG_EVENTS);
        let long = format!("[UFW BLOCK] IN=eth0 SRC=1.1.1.1 {}", "x".repeat(5000));
        assert!(parse_log(&long)[0].raw.len() <= 1024);
    }
    #[test]
    fn audit_load_verifies_chain_and_atomic_write() {
        let dir = std::env::temp_dir().join(format!("crabby-fw-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("audit.txt");
        let mut e = AuditEntry {
            seq: 1,
            unix: 42,
            actor: "a".into(),
            action: "firewall.status".into(),
            target: "-".into(),
            outcome: "read".into(),
            detail: "x\ry".into(),
            prev_hash: "genesis".into(),
            hash: String::new(),
        };
        e.hash = crate::audit_hash(&e);
        save_audit(&path, &[e.clone()]).unwrap();
        assert_eq!(load_audit(&path).unwrap(), vec![e.clone()]);
        // Tamper with the detail: chain verification must refuse.
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("x\\ry", "forged");
        std::fs::write(&path, text).unwrap();
        assert!(load_audit(&path).unwrap_err().contains("modified"));
        // Bounded read refuses oversized files by name.
        assert!(read_text_bounded(&path, 4).unwrap_err().contains("exceeds"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn audit_text_roundtrip() {
        let e = AuditEntry {
            seq: 1,
            unix: 42,
            actor: "a\tb".into(),
            action: "firewall.status".into(),
            target: "-".into(),
            outcome: "read".into(),
            detail: "x\ny".into(),
            prev_hash: "genesis".into(),
            hash: "abc".into(),
        };
        assert_eq!(
            audit_from_text(&audit_to_text(&[e.clone()])).unwrap(),
            vec![e]
        );
        assert!(audit_from_text("1\t2").is_err());
    }
    #[test]
    fn rule_label_not_colour_only() {
        let r = Rule::new_port(
            "ssh",
            Action::Allow,
            Direction::Inbound,
            Protocol::Tcp,
            (22, 22),
            Profile::Home,
            Backend::Ufw,
        );
        assert!(rule_a11y_label(&r, Locale::En).contains("Allow Inbound port 22"));
    }
}
