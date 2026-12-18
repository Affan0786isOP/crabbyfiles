//! Chrome i18n (en/fr/de/es). Document content, metadata and
//! status detail prose stay verbatim; only shell labels localize.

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
        match s.trim().to_ascii_lowercase().get(..2) {
            Some("fr") => Self::Fr,
            Some("de") => Self::De,
            Some("es") => Self::Es,
            _ => Self::En,
        }
    }
    pub fn from_env() -> Self {
        std::env::var("CRABBY_PDF_LOCALE")
            .or_else(|_| std::env::var("LANG"))
            .map(|v| Self::parse(&v))
            .unwrap_or_default()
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
pub fn tr(locale: Locale, key: &'static str) -> &'static str {
    let i = match locale {
        Locale::En => 0,
        Locale::Fr => 1,
        Locale::De => 2,
        Locale::Es => 3,
    };
    let row: &[&str; 4] = match key {
        "open" => &["Open", "Ouvrir", "Öffnen", "Abrir"],
        "fit_page" => &["Fit page", "Page", "Seite", "Página"],
        "fit_width" => &["Fit width", "Largeur", "Breite", "Ancho"],
        "search" => &["Search", "Chercher", "Suchen", "Buscar"],
        "highlight" => &["Highlight", "Marquer", "Mark.", "Resaltar"],
        "note" => &["Note", "Note", "Notiz", "Nota"],
        "save" => &["Save", "Sauver", "Sichern", "Guardar"],
        "bake" => &["Bake", "Intégrer", "Einbetten", "Integrar"],
        "print" => &["Print", "Imprimer", "Drucken", "Imprimir"],
        "files" => &["Files", "Fichiers", "Dateien", "Archivos"],
        "pages" => &["Pages", "Pages", "Seiten", "Páginas"],
        "notes" => &["Notes", "Notes", "Notizen", "Notas"],
        "layers" => &["Layers", "Calques", "Ebenen", "Capas"],
        "no_results" => &[
            "No results",
            "Aucun résultat",
            "Keine Treffer",
            "Sin resultados",
        ],
        "attachments" => &["Attachments", "Pièces jointes", "Anhänge", "Adjuntos"],
        "properties" => &["Properties", "Propriétés", "Eigenschaften", "Propiedades"],
        "links" => &["Links", "Liens", "Links", "Enlaces"],
        "page" => &["Page", "Page", "Seite", "Página"],
        "close" => &["Close", "Fermer", "Schließen", "Cerrar"],
        "title" => &["Title", "Titre", "Titel", "Título"],
        "author" => &["Author", "Auteur", "Autor", "Autor"],
        "subject" => &["Subject", "Sujet", "Betreff", "Asunto"],
        "keywords" => &["Keywords", "Mots-clés", "Stichwörter", "Palabras clave"],
        "creator" => &["Creator", "Créateur", "Ersteller", "Creador"],
        "producer" => &["Producer", "Producteur", "Produzent", "Productor"],
        "created" => &["Created", "Créé", "Erstellt", "Creado"],
        "modified" => &["Modified", "Modifié", "Geändert", "Modificado"],
        "language" => &["Language", "Langue", "Sprache", "Idioma"],
        "format" => &["Format", "Format", "Format", "Formato"],
        "file_size" => &["File size", "Taille", "Dateigröße", "Tamaño"],
        "document" => &["Document", "Document", "Dokument", "Documento"],
        "export_text" => &[
            "Export text",
            "Exporter le texte",
            "Text exportieren",
            "Exportar texto",
        ],
        "rotate" => &["Rotate", "Pivoter", "Drehen", "Girar"],
        "undo" => &["Undo", "Annuler", "Rückgängig", "Deshacer"],
        "redo" => &["Redo", "Rétablir", "Wiederholen", "Rehacer"],
        "forms" => &["Forms", "Formulaires", "Formulare", "Formularios"],
        "organize" => &["Organize", "Organiser", "Ordnen", "Organizar"],
        "organize_pages" => &[
            "Organize pages",
            "Organiser les pages",
            "Seiten ordnen",
            "Organizar páginas",
        ],
        "move_up" => &["Move up", "Monter", "Nach oben", "Subir"],
        "move_down" => &["Move down", "Descendre", "Nach unten", "Bajar"],
        "duplicate" => &["Duplicate", "Dupliquer", "Duplizieren", "Duplicar"],
        "delete" => &["Delete", "Supprimer", "Löschen", "Eliminar"],
        "insert_blank" => &[
            "Insert blank",
            "Page blanche",
            "Leerseite",
            "Página en blanco",
        ],
        "save_copy" => &["Save copy", "Enregistrer", "Kopie sichern", "Guardar copia"],
        "reset" => &["Reset", "Réinitialiser", "Zurücksetzen", "Restablecer"],
        "blank_page" => &[
            "Blank page",
            "Page blanche",
            "Leerseite",
            "Página en blanco",
        ],
        _ => return key,
    };
    row[i]
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locales() {
        assert_eq!(Locale::parse("fr_CA"), Locale::Fr);
        assert_eq!(tr(Locale::De, "search"), "Suchen");
        assert_eq!(tr(Locale::Es, "unknown"), "unknown");
        for key in [
            "properties",
            "links",
            "close",
            "title",
            "author",
            "subject",
            "keywords",
            "creator",
            "producer",
            "created",
            "modified",
            "language",
            "format",
            "file_size",
            "document",
            "organize",
            "organize_pages",
            "move_up",
            "move_down",
            "duplicate",
            "delete",
            "insert_blank",
            "save_copy",
            "reset",
            "blank_page",
        ] {
            for locale in [Locale::Fr, Locale::De, Locale::Es] {
                assert_ne!(tr(locale, key), key, "{key} untranslated");
            }
        }
    }
}
