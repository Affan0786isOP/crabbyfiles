//! Chrome i18n (en/fr/de/es). Track metadata, codec names and
//! probe/status prose stay verbatim English — stated limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Locale {
    #[default]
    En,
    Fr,
    De,
    Es,
}
impl Locale {
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().get(..2).unwrap_or("") {
            "fr" => Self::Fr,
            "de" => Self::De,
            "es" => Self::Es,
            _ => Self::En,
        }
    }
    pub fn from_env() -> Self {
        for k in ["CRABBY_MEDIA_LOCALE", "LANG"] {
            if let Ok(v) = std::env::var(k) {
                if !v.is_empty() {
                    return Self::parse(&v);
                }
            }
        }
        Self::En
    }
    pub fn tr(self, key: &str) -> &'static str {
        let row = KEYS.iter().find(|r| r.0 == key);
        match row {
            Some(r) => match self {
                Self::En => r.1,
                Self::Fr => r.2,
                Self::De => r.3,
                Self::Es => r.4,
            },
            None => "?",
        }
    }
}
const KEYS: &[(&str, &str, &str, &str, &str)] = &[
    ("browse", "BROWSE", "PARCOURIR", "STÖBERN", "EXPLORAR"),
    (
        "library",
        "Library",
        "Bibliothèque",
        "Bibliothek",
        "Biblioteca",
    ),
    ("songs", "Songs", "Morceaux", "Titel", "Canciones"),
    ("videos", "Videos", "Vidéos", "Videos", "Vídeos"),
    ("albums", "Albums", "Albums", "Alben", "Álbumes"),
    ("artists", "Artists", "Artistes", "Künstler", "Artistas"),
    (
        "playlists",
        "Playlists",
        "Listes de lecture",
        "Wiedergabelisten",
        "Listas",
    ),
    (
        "recent",
        "Recently played",
        "Récents",
        "Zuletzt gespielt",
        "Recientes",
    ),
    (
        "smart",
        "Smart playlists",
        "Listes auto",
        "Intelligente Listen",
        "Listas inteligentes",
    ),
    (
        "search",
        "Search title, artist, album (Ctrl+F)",
        "Rechercher titre, artiste, album (Ctrl+F)",
        "Titel, Künstler, Album suchen (Strg+F)",
        "Buscar título, artista, álbum (Ctrl+F)",
    ),
    (
        "search_short",
        "Search title or artist",
        "Rechercher titre ou artiste",
        "Titel oder Künstler suchen",
        "Buscar título o artista",
    ),
    (
        "search_focus",
        "Type to search - Esc clears",
        "Tapez pour rechercher - Échap efface",
        "Tippen zum Suchen - Esc löscht",
        "Escribe para buscar - Esc borra",
    ),
    (
        "queue_empty",
        "Queue is empty",
        "File d'attente vide",
        "Warteschlange leer",
        "La cola está vacía",
    ),
    ("demo", "DEMO DATA", "DÉMO", "DEMO", "DEMO"),
    ("light", "Light", "Clair", "Hell", "Claro"),
    ("dark", "Dark", "Sombre", "Dunkel", "Oscuro"),
];
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_complete_and_parse() {
        for r in KEYS {
            assert!(!r.1.is_empty() && !r.2.is_empty() && !r.3.is_empty() && !r.4.is_empty());
        }
        assert_eq!(Locale::parse("fr_FR.UTF-8"), Locale::Fr);
        assert_eq!(Locale::parse("de"), Locale::De);
        assert_eq!(Locale::parse("xx"), Locale::En);
        assert_eq!(Locale::Fr.tr("library"), "Bibliothèque");
    }
}
