//! Bundle completeness: preferences persistence, CSV export, health
//! summary and UI labels in four locales. Pure logic, no deps.

use crate::{Counts, Service, ServiceState, Startup, StateFilter, ThemeChoice};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    En,
    Fr,
    De,
    Es,
}

pub fn parse_locale(s: &str) -> Option<Locale> {
    match s
        .to_ascii_lowercase()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
    {
        "en" => Some(Locale::En),
        "fr" => Some(Locale::Fr),
        "de" => Some(Locale::De),
        "es" => Some(Locale::Es),
        _ => None,
    }
}

impl Locale {
    pub fn code(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::Fr => "fr",
            Locale::De => "de",
            Locale::Es => "es",
        }
    }
}

pub struct Labels {
    pub running: &'static str,
    pub stopped: &'static str,
    pub failed: &'static str,
    pub enabled_boot: &'static str,
    pub search: &'static str,
    pub service: &'static str,
    pub status: &'static str,
    pub startup: &'static str,
    pub dependencies: &'static str,
    pub no_matches: &'static str,
    pub no_selection: &'static str,
    pub refresh: &'static str,
}

pub fn labels(locale: Locale) -> Labels {
    match locale {
        Locale::En => Labels {
            running: "RUNNING",
            stopped: "STOPPED",
            failed: "FAILED",
            enabled_boot: "ENABLED AT BOOT",
            search: "Search name or description…",
            service: "Service",
            status: "Status",
            startup: "Startup",
            dependencies: "Dependencies",
            no_matches: "No services match",
            no_selection: "No service selected",
            refresh: "Refresh",
        },
        Locale::Fr => Labels {
            running: "EN COURS",
            stopped: "ARRÊTÉS",
            failed: "EN ÉCHEC",
            enabled_boot: "ACTIVÉS AU DÉMARRAGE",
            search: "Rechercher un nom ou une description…",
            service: "Service",
            status: "État",
            startup: "Démarrage",
            dependencies: "Dépendances",
            no_matches: "Aucun service ne correspond",
            no_selection: "Aucun service sélectionné",
            refresh: "Actualiser",
        },
        Locale::De => Labels {
            running: "LAUFEND",
            stopped: "GESTOPPT",
            failed: "FEHLGESCHLAGEN",
            enabled_boot: "BEIM BOOT AKTIVIERT",
            search: "Name oder Beschreibung suchen…",
            service: "Dienst",
            status: "Status",
            startup: "Starttyp",
            dependencies: "Abhängigkeiten",
            no_matches: "Keine Dienste gefunden",
            no_selection: "Kein Dienst ausgewählt",
            refresh: "Aktualisieren",
        },
        Locale::Es => Labels {
            running: "EN EJECUCIÓN",
            stopped: "DETENIDOS",
            failed: "CON ERRORES",
            enabled_boot: "ACTIVADOS AL ARRANCAR",
            search: "Buscar nombre o descripción…",
            service: "Servicio",
            status: "Estado",
            startup: "Inicio",
            dependencies: "Dependencias",
            no_matches: "Ningún servicio coincide",
            no_selection: "Ningún servicio seleccionado",
            refresh: "Actualizar",
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub theme: Option<ThemeChoice>,
    pub filter: StateFilter,
    pub query: String,
    pub selected: Option<String>,
    pub locale: Locale,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: None,
            filter: StateFilter::All,
            query: String::new(),
            selected: None,
            locale: Locale::En,
        }
    }
}

pub fn filter_name(f: StateFilter) -> &'static str {
    match f {
        StateFilter::All => "all",
        StateFilter::Running => "running",
        StateFilter::Stopped => "stopped",
        StateFilter::Failed => "failed",
        StateFilter::Enabled => "enabled",
        StateFilter::Disabled => "disabled",
    }
}

pub fn parse_filter(s: &str) -> Option<StateFilter> {
    StateFilter::ALL.into_iter().find(|f| filter_name(*f) == s)
}

pub fn serialize_prefs(p: &Prefs) -> String {
    let theme = match p.theme {
        Some(ThemeChoice::Light) => "light",
        Some(ThemeChoice::Dark) => "dark",
        Some(ThemeChoice::Glass) => "glass",
        None => "",
    };
    format!(
        "# crabby-services preferences\ntheme={theme}\nfilter={}\nlocale={}\nquery={}\nselected={}\n",
        filter_name(p.filter),
        p.locale.code(),
        p.query.replace('\n', " "),
        p.selected.as_deref().unwrap_or(""),
    )
}

pub fn parse_prefs(text: &str) -> Prefs {
    let mut p = Prefs::default();
    for line in text.lines() {
        let Some((k, v)) = line.trim().split_once('=') else {
            continue;
        };
        match k.trim() {
            "theme" => p.theme = crate::parse_theme(v.trim()),
            "filter" => {
                if let Some(f) = parse_filter(v.trim()) {
                    p.filter = f;
                }
            }
            "locale" => {
                if let Some(l) = parse_locale(v.trim()) {
                    p.locale = l;
                }
            }
            "query" => p.query = v.trim().chars().take(200).collect(),
            "selected" if !v.trim().is_empty() => p.selected = Some(v.trim().to_string()),
            _ => {}
        }
    }
    p
}

pub fn prefs_path() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("CRABBY_SERVICES_PREFS") {
        return Some(p.into());
    }
    let home = std::env::var("HOME").ok()?;
    Some(std::path::PathBuf::from(home).join(".config/crabby-services/prefs.txt"))
}

pub fn load_prefs() -> Prefs {
    prefs_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse_prefs(&t))
        .unwrap_or_default()
}

pub fn save_prefs(p: &Prefs) -> Result<(), String> {
    let path = prefs_path().ok_or("no HOME for preferences")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, serialize_prefs(p)).map_err(|e| e.to_string())
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn export_csv(services: &[Service]) -> String {
    let mut out = String::from(
        "id,name,description,state,startup,load_state,active_state,sub_state,main_pid,backend\n",
    );
    for s in services {
        let row = [
            s.id.clone(),
            s.name.clone(),
            s.description.clone(),
            s.state.label().to_ascii_lowercase(),
            s.startup.label().to_ascii_lowercase(),
            s.load_state.clone(),
            s.active_state.clone(),
            s.sub_state.clone(),
            s.main_pid.map(|p| p.to_string()).unwrap_or_default(),
            s.backend.label().to_string(),
        ];
        out.push_str(
            &row.iter()
                .map(|f| csv_field(f))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Health {
    pub counts: Counts,
    pub unknown: usize,
    pub masked: usize,
    pub verdict: String,
}

pub fn health(services: &[Service]) -> Health {
    let counts = crate::counts(services);
    let unknown = services
        .iter()
        .filter(|s| s.state == ServiceState::Unknown)
        .count();
    let masked = services
        .iter()
        .filter(|s| s.startup == Startup::Masked)
        .count();
    let verdict = if services.is_empty() {
        "no services discovered".to_string()
    } else if counts.failed > 0 {
        format!("{} failed service(s) need attention", counts.failed)
    } else if unknown > 0 {
        format!("no failures known; {unknown} service(s) have unknown state (offline listing)")
    } else {
        "all discovered services healthy".to_string()
    };
    Health {
        counts,
        unknown,
        masked,
        verdict,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo_services;

    #[test]
    fn prefs_roundtrip_and_garbage() {
        let p = Prefs {
            theme: Some(ThemeChoice::Dark),
            filter: StateFilter::Failed,
            query: "ssh".into(),
            selected: Some("sshd.service".into()),
            locale: Locale::Fr,
        };
        assert_eq!(parse_prefs(&serialize_prefs(&p)), p);
        let g = parse_prefs("theme=neon\nfilter=bogus\nlocale=xx\njunk\n");
        assert_eq!(g, Prefs::default());
    }

    #[test]
    fn csv_escapes_and_health() {
        let mut svcs = demo_services();
        svcs[0].description = "a, \"quoted\" desc".into();
        let csv = export_csv(&svcs);
        assert!(csv.starts_with("id,name,"));
        assert!(csv.contains("\"a, \"\"quoted\"\" desc\""));
        let h = health(&svcs);
        assert_eq!(h.counts.total, svcs.len());
        assert!(h.verdict.contains("failed"));
        assert_eq!(health(&[]).verdict, "no services discovered");
    }

    #[test]
    fn locales_parse_and_differ() {
        assert_eq!(parse_locale("fr-FR"), Some(Locale::Fr));
        assert_eq!(parse_locale("de_DE"), Some(Locale::De));
        assert_eq!(parse_locale("pt"), None);
        assert_ne!(labels(Locale::Fr).running, labels(Locale::En).running);
        assert_ne!(
            labels(Locale::Es).dependencies,
            labels(Locale::De).dependencies
        );
    }
}
