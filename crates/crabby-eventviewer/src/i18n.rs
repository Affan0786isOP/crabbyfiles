//! Minimal UI-string localization (En/Fr/De/Es) for Event Viewer
//! chrome labels. Event messages themselves are never translated —
//! they are evidence. Unknown locales fall back to English.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    En,
    Fr,
    De,
    Es,
}

impl Locale {
    pub fn parse(s: &str) -> Option<Locale> {
        match s.trim().to_ascii_lowercase().split(['-', '_']).next()? {
            "en" => Some(Locale::En),
            "fr" => Some(Locale::Fr),
            "de" => Some(Locale::De),
            "es" => Some(Locale::Es),
            _ => None,
        }
    }
    pub fn from_env() -> Locale {
        for var in ["CRABBY_EV_LOCALE", "LC_ALL", "LANG"] {
            if let Ok(v) = std::env::var(var) {
                if let Some(l) = Locale::parse(&v) {
                    return l;
                }
            }
        }
        Locale::En
    }
    pub fn code(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::Fr => "fr",
            Locale::De => "de",
            Locale::Es => "es",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    Title,
    Sources,
    Levels,
    Search,
    Refresh,
    Export,
    ClearView,
    EventDetail,
    NoEvents,
    SavedViews,
    Follow,
    Following,
    Time,
    Level,
    Provider,
    Message,
}

pub fn tr(locale: Locale, msg: Msg) -> &'static str {
    use Locale::*;
    use Msg::*;
    match (locale, msg) {
        (En, Title) => "Event Viewer",
        (Fr, Title) => "Observateur d'événements",
        (De, Title) => "Ereignisanzeige",
        (Es, Title) => "Visor de eventos",
        (En, Sources) => "SOURCES",
        (Fr, Sources) => "SOURCES",
        (De, Sources) => "QUELLEN",
        (Es, Sources) => "ORÍGENES",
        (En, Levels) => "LEVELS",
        (Fr, Levels) => "NIVEAUX",
        (De, Levels) => "STUFEN",
        (Es, Levels) => "NIVELES",
        (En, Search) => "Search events",
        (Fr, Search) => "Rechercher",
        (De, Search) => "Ereignisse suchen",
        (Es, Search) => "Buscar eventos",
        (En, Refresh) => "Refresh",
        (Fr, Refresh) => "Actualiser",
        (De, Refresh) => "Aktualisieren",
        (Es, Refresh) => "Actualizar",
        (En, Export) => "Export",
        (Fr, Export) => "Exporter",
        (De, Export) => "Exportieren",
        (Es, Export) => "Exportar",
        (En, ClearView) => "Clear view",
        (Fr, ClearView) => "Effacer la vue",
        (De, ClearView) => "Ansicht leeren",
        (Es, ClearView) => "Borrar vista",
        (En, EventDetail) => "EVENT DETAIL",
        (Fr, EventDetail) => "DÉTAIL DE L'ÉVÉNEMENT",
        (De, EventDetail) => "EREIGNISDETAILS",
        (Es, EventDetail) => "DETALLE DEL EVENTO",
        (En, NoEvents) => "No events match the current filter.",
        (Fr, NoEvents) => "Aucun événement ne correspond au filtre.",
        (De, NoEvents) => "Keine Ereignisse entsprechen dem Filter.",
        (Es, NoEvents) => "Ningún evento coincide con el filtro.",
        (En, SavedViews) => "SAVED VIEWS",
        (Fr, SavedViews) => "VUES ENREGISTRÉES",
        (De, SavedViews) => "GESPEICHERTE ANSICHTEN",
        (Es, SavedViews) => "VISTAS GUARDADAS",
        (En, Follow) => "Follow",
        (Fr, Follow) => "Suivre",
        (De, Follow) => "Folgen",
        (Es, Follow) => "Seguir",
        (En, Following) => "Following",
        (Fr, Following) => "Suivi actif",
        (De, Following) => "Folgt",
        (Es, Following) => "Siguiendo",
        (En, Time) => "Time",
        (Fr, Time) => "Heure",
        (De, Time) => "Zeit",
        (Es, Time) => "Hora",
        (En, Level) => "Level",
        (Fr, Level) => "Niveau",
        (De, Level) => "Stufe",
        (Es, Level) => "Nivel",
        (En, Provider) => "Provider",
        (Fr, Provider) => "Fournisseur",
        (De, Provider) => "Anbieter",
        (Es, Provider) => "Proveedor",
        (En, Message) => "Message",
        (Fr, Message) => "Message",
        (De, Message) => "Nachricht",
        (Es, Message) => "Mensaje",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_fallback() {
        assert_eq!(Locale::parse("fr_FR.UTF-8"), Some(Locale::Fr));
        assert_eq!(Locale::parse("de-DE"), Some(Locale::De));
        assert_eq!(Locale::parse("xx"), None);
        assert_ne!(tr(Locale::Fr, Msg::Title), tr(Locale::En, Msg::Title));
        for l in [Locale::En, Locale::Fr, Locale::De, Locale::Es] {
            assert!(!tr(l, Msg::NoEvents).is_empty());
        }
    }
}
