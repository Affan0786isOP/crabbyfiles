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
        "fit_page" => &[
            "Fit page",
            "Page",
            "Seite",
            "Página",
        ],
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
    }
}
