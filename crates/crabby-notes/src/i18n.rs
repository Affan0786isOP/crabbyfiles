//! Notes chrome i18n: En/Fr/De/Es labels for the window
//! chrome (sidebar views, search, panel headings/buttons,
//! status-ready line). Note titles/bodies/tags are user
//! content and are never translated. Locale comes from
//! `--locale`, `CRABBY_NOTES_LOCALE`, `LC_ALL`, or `LANG`; unknown
//! values fall back to English rather than guessing.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    En,
    Fr,
    De,
    Es,
}

impl Locale {
    pub fn parse(s: &str) -> Option<Self> {
        let head = s
            .trim()
            .to_ascii_lowercase()
            .split(['-', '_', '.'])
            .next()
            .unwrap_or("")
            .to_string();
        match head.as_str() {
            "en" => Some(Self::En),
            "fr" => Some(Self::Fr),
            "de" => Some(Self::De),
            "es" => Some(Self::Es),
            _ => None,
        }
    }

    pub fn from_env() -> Self {
        for key in ["CRABBY_NOTES_LOCALE", "LC_ALL", "LANG"] {
            if let Ok(v) = std::env::var(key) {
                if let Some(locale) = Self::parse(&v) {
                    return locale;
                }
            }
        }
        Self::En
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Fr => "fr",
            Self::De => "de",
            Self::Es => "es",
        }
    }
}

/// Chrome string keys. Every key must exist in every locale;
/// the completeness test enforces it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    NewNote,
    SearchNotes,
    Library,
    Notebooks,
    Tags,
    AllNotes,
    Pinned,
    Archived,
    Trash,
    Unfiled,
    History,
    Links,
    Export,
    ExportAll,
    ExportNotebook,
    ImportNotes,
    ImportFolder,
    SyncFolder,
    SyncNow,
    Ready,
    NoMatches,
    Untitled,
}

const EN: &[(Key, &str)] = &[
    (Key::NewNote, "New Note"),
    (Key::SearchNotes, "Search notes"),
    (Key::Library, "Library"),
    (Key::Notebooks, "NOTEBOOKS"),
    (Key::Tags, "TAGS"),
    (Key::AllNotes, "All Notes"),
    (Key::Pinned, "Pinned"),
    (Key::Archived, "Archived"),
    (Key::Trash, "Trash"),
    (Key::Unfiled, "Unfiled"),
    (Key::History, "History"),
    (Key::Links, "Links"),
    (Key::Export, "Export"),
    (Key::ExportAll, "Export all notes (.md)"),
    (Key::ExportNotebook, "Export notebook (.md)"),
    (Key::ImportNotes, "Import notes (.md)"),
    (Key::ImportFolder, "Import folder path"),
    (Key::SyncFolder, "Sync folder path"),
    (Key::SyncNow, "Sync with folder"),
    (Key::Ready, "Ready · local-first · folder sync ready"),
    (Key::NoMatches, "No matches"),
    (Key::Untitled, "Untitled note"),
];
const FR: &[(Key, &str)] = &[
    (Key::NewNote, "Nouvelle note"),
    (Key::SearchNotes, "Rechercher"),
    (Key::Library, "Bibliothèque"),
    (Key::Notebooks, "CARNETS"),
    (Key::Tags, "ÉTIQUETTES"),
    (Key::AllNotes, "Toutes les notes"),
    (Key::Pinned, "Épinglées"),
    (Key::Archived, "Archivées"),
    (Key::Trash, "Corbeille"),
    (Key::Unfiled, "Sans carnet"),
    (Key::History, "Historique"),
    (Key::Links, "Liens"),
    (Key::Export, "Exporter"),
    (Key::ExportAll, "Exporter toutes les notes (.md)"),
    (Key::ExportNotebook, "Exporter le carnet (.md)"),
    (Key::ImportNotes, "Importer des notes (.md)"),
    (Key::ImportFolder, "Chemin du dossier d'import"),
    (Key::SyncFolder, "Chemin du dossier de synchro"),
    (Key::SyncNow, "Synchroniser avec le dossier"),
    (Key::Ready, "Prêt · local d'abord · synchro dossier prête"),
    (Key::NoMatches, "Aucun résultat"),
    (Key::Untitled, "Note sans titre"),
];
const DE: &[(Key, &str)] = &[
    (Key::NewNote, "Neue Notiz"),
    (Key::SearchNotes, "Notizen suchen"),
    (Key::Library, "Bibliothek"),
    (Key::Notebooks, "NOTIZBÜCHER"),
    (Key::Tags, "TAGS"),
    (Key::AllNotes, "Alle Notizen"),
    (Key::Pinned, "Angeheftet"),
    (Key::Archived, "Archiviert"),
    (Key::Trash, "Papierkorb"),
    (Key::Unfiled, "Ohne Notizbuch"),
    (Key::History, "Verlauf"),
    (Key::Links, "Links"),
    (Key::Export, "Exportieren"),
    (Key::ExportAll, "Alle Notizen exportieren (.md)"),
    (Key::ExportNotebook, "Notizbuch exportieren (.md)"),
    (Key::ImportNotes, "Notizen importieren (.md)"),
    (Key::ImportFolder, "Importordner-Pfad"),
    (Key::SyncFolder, "Sync-Ordner-Pfad"),
    (Key::SyncNow, "Mit Ordner synchronisieren"),
    (Key::Ready, "Bereit · lokal zuerst · Ordner-Sync bereit"),
    (Key::NoMatches, "Keine Treffer"),
    (Key::Untitled, "Unbenannte Notiz"),
];
const ES: &[(Key, &str)] = &[
    (Key::NewNote, "Nueva nota"),
    (Key::SearchNotes, "Buscar notas"),
    (Key::Library, "Biblioteca"),
    (Key::Notebooks, "CUADERNOS"),
    (Key::Tags, "ETIQUETAS"),
    (Key::AllNotes, "Todas las notas"),
    (Key::Pinned, "Fijadas"),
    (Key::Archived, "Archivadas"),
    (Key::Trash, "Papelera"),
    (Key::Unfiled, "Sin cuaderno"),
    (Key::History, "Historial"),
    (Key::Links, "Enlaces"),
    (Key::Export, "Exportar"),
    (Key::ExportAll, "Exportar todas las notas (.md)"),
    (Key::ExportNotebook, "Exportar cuaderno (.md)"),
    (Key::ImportNotes, "Importar notas (.md)"),
    (Key::ImportFolder, "Ruta de la carpeta de importación"),
    (Key::SyncFolder, "Ruta de la carpeta de sincronización"),
    (Key::SyncNow, "Sincronizar con la carpeta"),
    (Key::Ready, "Listo · local primero · sincronización lista"),
    (Key::NoMatches, "Sin resultados"),
    (Key::Untitled, "Nota sin título"),
];

pub fn tr(locale: Locale, key: Key) -> &'static str {
    let table = match locale {
        Locale::En => EN,
        Locale::Fr => FR,
        Locale::De => DE,
        Locale::Es => ES,
    };
    table
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v)
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_complete_and_parse() {
        for table in [EN, FR, DE, ES] {
            assert_eq!(table.len(), EN.len());
            for (key, _) in EN {
                assert!(table.iter().any(|(k, v)| k == key && !v.is_empty()));
            }
        }
        assert_eq!(Locale::parse("fr_FR.UTF-8"), Some(Locale::Fr));
        assert_eq!(Locale::parse("de-DE"), Some(Locale::De));
        assert_eq!(Locale::parse("ja"), None);
        assert_ne!(tr(Locale::Fr, Key::NewNote), tr(Locale::En, Key::NewNote));
    }
}
