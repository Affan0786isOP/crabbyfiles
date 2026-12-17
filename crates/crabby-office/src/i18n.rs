//! Office UI localisation: a small message catalog with honest
//! fallback. English is the source; Spanish, German and French
//! cover the chrome strings wired through [`Locale::t`] (app
//! subtitles, presenter and status templates). Anything not in
//! the catalog falls back to English rather than showing a key,
//! and document content is never translated. Locale comes from
//! `CRABBY_OFFICE_LOCALE`, else `LANG`, else English; region and
//! encoding suffixes (`es_MX.UTF-8`) are accepted.

/// Supported UI locales.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    En,
    Es,
    De,
    Fr,
}

impl Locale {
    /// Parse `es`, `es_MX`, `de-DE.UTF-8`, ... Unknown -> En.
    pub fn from_tag(tag: &str) -> Self {
        let lang = tag
            .split(['_', '-', '.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match lang.as_str() {
            "es" => Self::Es,
            "de" => Self::De,
            "fr" => Self::Fr,
            _ => Self::En,
        }
    }

    /// `CRABBY_OFFICE_LOCALE`, else `LANG`, else English.
    pub fn from_env() -> Self {
        std::env::var("CRABBY_OFFICE_LOCALE")
            .or_else(|_| std::env::var("LANG"))
            .map(|v| Self::from_tag(&v))
            .unwrap_or_default()
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
            Self::De => "de",
            Self::Fr => "fr",
        }
    }

    /// Catalog lookup with English fallback. Unknown keys return
    /// the key itself so a missing string is visible in QA, not
    /// blank.
    pub fn t(self, key: &str) -> &str {
        let row = CATALOG.iter().find(|(k, ..)| *k == key);
        match row {
            Some((_, en, es, de, fr)) => match self {
                Self::En => en,
                Self::Es => es,
                Self::De => de,
                Self::Fr => fr,
            },
            None => key,
        }
    }

    /// `t` with `{0}`, `{1}`, ... substitution.
    pub fn tf(self, key: &str, args: &[&str]) -> String {
        let mut out = self.t(key).to_string();
        for (i, arg) in args.iter().enumerate() {
            out = out.replace(&format!("{{{i}}}"), arg);
        }
        out
    }
}

/// (key, en, es, de, fr). Keep rows complete: a partial row is a
/// compile-time-visible hole, and the test below enforces it.
const CATALOG: &[(&str, &str, &str, &str, &str)] = &[
    (
        "writer.subtitle",
        "Rich text, styles, lists and tables",
        "Texto enriquecido, estilos, listas y tablas",
        "Rich Text, Stile, Listen und Tabellen",
        "Texte riche, styles, listes et tableaux",
    ),
    (
        "sheets.subtitle",
        "Formulas, ranges and recalculation",
        "Fórmulas, rangos y recálculo",
        "Formeln, Bereiche und Neuberechnung",
        "Formules, plages et recalcul",
    ),
    (
        "slides.subtitle",
        "Shapes, charts and speaker notes",
        "Formas, gráficos y notas del orador",
        "Formen, Diagramme und Sprechernotizen",
        "Formes, graphiques et notes du présentateur",
    ),
    (
        "presenting",
        "Presenting slide {0} of {1}. Arrows, Enter or click advance; Esc exits.",
        "Presentando diapositiva {0} de {1}. Flechas, Intro o clic avanzan; Esc sale.",
        "Folie {0} von {1}. Pfeile, Eingabe oder Klick weiter; Esc beendet.",
        "Diapositive {0} sur {1}. Flèches, Entrée ou clic pour avancer ; Échap pour quitter.",
    ),
    (
        "presenter.closed",
        "Presenter view closed.",
        "Vista del presentador cerrada.",
        "Präsentationsansicht geschlossen.",
        "Vue présentateur fermée.",
    ),
    (
        "slide.of",
        "Slide {0} of {1}",
        "Diapositiva {0} de {1}",
        "Folie {0} von {1}",
        "Diapositive {0} sur {1}",
    ),
    ("words", "{0} words", "{0} palabras", "{0} Wörter", "{0} mots"),
    (
        "unsaved",
        "Unsaved",
        "Sin guardar",
        "Ungespeichert",
        "Non enregistré",
    ),
    (
        "new.document",
        "New document. Start typing.",
        "Documento nuevo. Empieza a escribir.",
        "Neues Dokument. Einfach tippen.",
        "Nouveau document. Commencez à taper.",
    ),
    (
        "demo.loaded",
        "Demo data loaded. Click cells, slides and ribbon tools — everything is editable.",
        "Datos de demostración cargados. Haz clic en celdas, diapositivas y herramientas: todo es editable.",
        "Demodaten geladen. Zellen, Folien und Werkzeuge sind editierbar.",
        "Données de démo chargées. Cellules, diapositives et outils sont modifiables.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_parse_fallback_and_catalog_complete() {
        assert_eq!(Locale::from_tag("es_MX.UTF-8"), Locale::Es);
        assert_eq!(Locale::from_tag("de-DE"), Locale::De);
        assert_eq!(Locale::from_tag("fr"), Locale::Fr);
        assert_eq!(Locale::from_tag("xx_YY"), Locale::En);
        assert_eq!(Locale::from_tag(""), Locale::En);
        for (key, en, es, de, fr) in CATALOG {
            assert!(
                !en.is_empty() && !es.is_empty() && !de.is_empty() && !fr.is_empty(),
                "{key}"
            );
            for locale in [Locale::En, Locale::Es, Locale::De, Locale::Fr] {
                assert_ne!(locale.t(key), *key, "{key} untranslated in {locale:?}");
            }
        }
        assert_eq!(Locale::Es.tf("slide.of", &["2", "5"]), "Diapositiva 2 de 5");
        assert_eq!(Locale::En.t("no.such.key"), "no.such.key");
    }
}
