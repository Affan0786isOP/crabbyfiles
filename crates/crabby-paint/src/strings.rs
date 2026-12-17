//! Paint chrome strings (i18n): toolbar, tool names and
//! panel headings in English, Spanish, French and German,
//! selected by `CRABBY_LANG` / `LANG` through the foundation
//! locale parser (fallback chain ends in English). Status
//! messages and deeper panel copy remain English for now —
//! labelled honestly in the README; unknown keys/locales
//! fall back to the English string, never to a key name.

use foundation::i18n::Locale;

/// (key, en, es, fr, de)
const STRINGS: &[(&str, &str, &str, &str, &str)] = &[
    ("new", "New", "Nuevo", "Nouveau", "Neu"),
    ("open", "Open", "Abrir", "Ouvrir", "Öffnen"),
    (
        "save_png",
        "Save PNG",
        "Guardar PNG",
        "Enregistrer PNG",
        "PNG speichern",
    ),
    (
        "save_bmp",
        "Save BMP",
        "Guardar BMP",
        "Enregistrer BMP",
        "BMP speichern",
    ),
    (
        "save_project",
        "Save Project",
        "Guardar proyecto",
        "Enregistrer le projet",
        "Projekt speichern",
    ),
    ("brush", "Brush", "Pincel", "Pinceau", "Pinsel"),
    ("image", "Image", "Imagen", "Image", "Bild"),
    ("undo", "Undo", "Deshacer", "Annuler", "Rückgängig"),
    ("redo", "Redo", "Rehacer", "Rétablir", "Wiederholen"),
    ("tools", "Tools", "Herramientas", "Outils", "Werkzeuge"),
    ("layers", "Layers", "Capas", "Calques", "Ebenen"),
    ("adjust", "Adjust", "Ajustar", "Ajuster", "Anpassen"),
    (
        "selection",
        "Selection",
        "Selección",
        "Sélection",
        "Auswahl",
    ),
    (
        "transform",
        "Transform",
        "Transformar",
        "Transformer",
        "Transformieren",
    ),
    (
        "brush_size",
        "Brush size",
        "Tamaño del pincel",
        "Taille du pinceau",
        "Pinselgröße",
    ),
    (
        "recent_files",
        "Recent files",
        "Archivos recientes",
        "Fichiers récents",
        "Zuletzt verwendet",
    ),
    (
        "layer_name",
        "Layer name",
        "Nombre de capa",
        "Nom du calque",
        "Ebenenname",
    ),
    (
        "brush_dynamics",
        "Brush dynamics",
        "Dinámica del pincel",
        "Dynamique du pinceau",
        "Pinseldynamik",
    ),
    ("tool_pencil", "Pencil", "Lápiz", "Crayon", "Stift"),
    ("tool_brush", "Brush", "Pincel", "Pinceau", "Pinsel"),
    (
        "tool_spray",
        "Spray",
        "Aerógrafo",
        "Aérographe",
        "Sprühdose",
    ),
    ("tool_eraser", "Eraser", "Borrador", "Gomme", "Radierer"),
    ("tool_fill", "Fill", "Relleno", "Remplissage", "Füllen"),
    (
        "tool_gradient",
        "Gradient",
        "Degradado",
        "Dégradé",
        "Verlauf",
    ),
    ("tool_line", "Line", "Línea", "Ligne", "Linie"),
    (
        "tool_rect",
        "Rectangle",
        "Rectángulo",
        "Rectangle",
        "Rechteck",
    ),
    (
        "tool_rounded",
        "Rounded",
        "Redondeado",
        "Arrondi",
        "Abgerundet",
    ),
    ("tool_ellipse", "Ellipse", "Elipse", "Ellipse", "Ellipse"),
    (
        "tool_triangle",
        "Triangle",
        "Triángulo",
        "Triangle",
        "Dreieck",
    ),
    ("tool_star", "Star", "Estrella", "Étoile", "Stern"),
    (
        "tool_select",
        "Select",
        "Seleccionar",
        "Sélectionner",
        "Auswählen",
    ),
    ("tool_picker", "Picker", "Cuentagotas", "Pipette", "Pipette"),
    ("tool_text", "Text", "Texto", "Texte", "Text"),
];

/// Language for this session: `CRABBY_LANG`, else `LANG`,
/// else English. Only the primary subtag matters here.
pub fn session_language() -> String {
    let tag = std::env::var("CRABBY_LANG")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| std::env::var("LANG").ok())
        .unwrap_or_else(|| "en".into());
    Locale::parse(&tag).language
}

/// Translated chrome string for `key` in `language`
/// (primary subtag); English fallback for unknown
/// language or key.
pub fn tr(language: &str, key: &str) -> &'static str {
    for (k, en, es, fr, de) in STRINGS {
        if *k == key {
            return match language {
                "es" => es,
                "fr" => fr,
                "de" => de,
                _ => en,
            };
        }
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_strings_translate_with_english_fallback() {
        assert_eq!(tr("es", "open"), "Abrir");
        assert_eq!(tr("fr", "layers"), "Calques");
        assert_eq!(tr("de", "tool_eraser"), "Radierer");
        assert_eq!(tr("ja", "open"), "Open", "unknown language falls back");
        assert_eq!(tr("es", "no-such-key"), "");
        // Every key has all four languages non-empty.
        for (k, en, es, fr, de) in STRINGS {
            assert!(
                !en.is_empty() && !es.is_empty() && !fr.is_empty() && !de.is_empty(),
                "{k}"
            );
        }
    }
}
