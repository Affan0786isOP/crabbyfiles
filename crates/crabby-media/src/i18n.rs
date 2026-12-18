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
    ("glass", "Glass", "Verre", "Glas", "Cristal"),
    ("play", "Play", "Lire", "Abspielen", "Reproducir"),
    (
        "play_next",
        "Play next",
        "Lire ensuite",
        "Als nächstes",
        "Reproducir siguiente",
    ),
    ("remove", "Remove", "Retirer", "Entfernen", "Quitar"),
    (
        "new_playlist",
        "New playlist",
        "Nouvelle liste",
        "Neue Liste",
        "Nueva lista",
    ),
    (
        "next_playlist",
        "Next playlist",
        "Liste suivante",
        "Nächste Liste",
        "Lista siguiente",
    ),
    (
        "add_to_playlist",
        "Add to playlist",
        "Ajouter à la liste",
        "Zur Liste",
        "Añadir a lista",
    ),
    ("title", "Title", "Titre", "Titel", "Título"),
    ("artist", "Artist", "Artiste", "Künstler", "Artista"),
    ("album", "Album", "Album", "Album", "Álbum"),
    ("time", "Time", "Durée", "Dauer", "Duración"),
    (
        "nothing_here",
        "Nothing here yet.",
        "Rien ici pour l'instant.",
        "Noch nichts hier.",
        "Nada por aquí todavía.",
    ),
    (
        "empty_playlists_hint",
        "Add tracks with Add to playlist from any view.",
        "Ajoutez des morceaux depuis n'importe quelle vue.",
        "Fügen Sie Titel aus jeder Ansicht hinzu.",
        "Añade pistas desde cualquier vista.",
    ),
    (
        "empty_add_folder",
        "Add a folder: crabby-media ~/Music",
        "Ajoutez un dossier : crabby-media ~/Music",
        "Ordner hinzufügen: crabby-media ~/Music",
        "Añade una carpeta: crabby-media ~/Music",
    ),
    (
        "empty_no_matches",
        "No matches - Esc clears the search.",
        "Aucun résultat - Échap efface la recherche.",
        "Keine Treffer - Esc löscht die Suche.",
        "Sin resultados - Esc borra la búsqueda.",
    ),
    (
        "up_next",
        "Up next",
        "À suivre",
        "Als nächstes",
        "A continuación",
    ),
    ("shuffle", "SHUFFLE", "ALÉATOIRE", "ZUFALL", "ALEATORIO"),
    (
        "subtitles",
        "Subtitles",
        "Sous-titres",
        "Untertitel",
        "Subtítulos",
    ),
    (
        "no_subtitles",
        "No subtitle tracks found",
        "Aucune piste de sous-titres",
        "Keine Untertitelspuren gefunden",
        "No se encontraron subtítulos",
    ),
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
        // Every key the GUI asks for resolves (never "?").
        for key in [
            "browse",
            "library",
            "songs",
            "videos",
            "albums",
            "artists",
            "playlists",
            "recent",
            "smart",
            "search",
            "search_short",
            "search_focus",
            "queue_empty",
            "demo",
            "light",
            "dark",
            "glass",
            "play",
            "play_next",
            "remove",
            "new_playlist",
            "next_playlist",
            "add_to_playlist",
            "title",
            "artist",
            "album",
            "time",
            "nothing_here",
            "empty_playlists_hint",
            "empty_add_folder",
            "empty_no_matches",
            "up_next",
            "shuffle",
            "subtitles",
            "no_subtitles",
        ] {
            for locale in [Locale::En, Locale::Fr, Locale::De, Locale::Es] {
                assert_ne!(locale.tr(key), "?", "{key}");
            }
        }
    }
}
