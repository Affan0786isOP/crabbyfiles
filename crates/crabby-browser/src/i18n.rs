//! Browser chrome localization on `foundation::i18n`.
//!
//! Catalogs for en/es/fr/de/ar cover the main chrome surfaces
//! (tab strip, toolbar, menu, internal-page titles, clear-data
//! and script dialogs, settings language row). Deeper strings
//! fall back to English through the catalog chain -- labeled
//! partial coverage, not a claim of full localization. Arabic
//! is RTL: the locale direction feeds `SuiteA11y::set_rtl`
//! (Tab order) and the settings row says so; full mirrored
//! chrome layout is not done yet.

use foundation::i18n::{Locale, MessageCatalog, PluralCategory};

/// (id, native name) for the settings language picker.
pub const LANGUAGES: [(&str, &str); 5] = [
    ("en", "English"),
    ("es", "Español"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("ar", "العربية"),
];

/// key -> [en, es, fr, de, ar]
const STRINGS: &[(&str, [&str; 5])] = &[
    (
        "new_tab",
        [
            "New tab",
            "Nueva pestaña",
            "Nouvel onglet",
            "Neuer Tab",
            "علامة تبويب جديدة",
        ],
    ),
    ("back", ["Back", "Atrás", "Précédent", "Zurück", "رجوع"]),
    (
        "forward",
        ["Forward", "Adelante", "Suivant", "Vorwärts", "تقدم"],
    ),
    (
        "reload",
        [
            "Reload",
            "Recargar",
            "Actualiser",
            "Neu laden",
            "إعادة تحميل",
        ],
    ),
    (
        "home",
        ["Home", "Inicio", "Accueil", "Startseite", "الصفحة الرئيسية"],
    ),
    (
        "address_placeholder",
        [
            "Search or enter web address",
            "Buscar o escribir una dirección web",
            "Rechercher ou saisir une adresse web",
            "Suchen oder Webadresse eingeben",
            "ابحث أو أدخل عنوان ويب",
        ],
    ),
    (
        "history",
        ["History", "Historial", "Historique", "Verlauf", "السجل"],
    ),
    (
        "bookmarks",
        [
            "Bookmarks",
            "Marcadores",
            "Signets",
            "Lesezeichen",
            "الإشارات المرجعية",
        ],
    ),
    (
        "downloads",
        [
            "Downloads",
            "Descargas",
            "Téléchargements",
            "Downloads",
            "التنزيلات",
        ],
    ),
    (
        "settings",
        [
            "Settings",
            "Configuración",
            "Paramètres",
            "Einstellungen",
            "الإعدادات",
        ],
    ),
    (
        "about",
        [
            "About Crabby Browser",
            "Acerca de Crabby Browser",
            "À propos de Crabby Browser",
            "Über Crabby Browser",
            "حول متصفح كرابي",
        ],
    ),
    ("menu", ["Menu", "Menú", "Menu", "Menü", "القائمة"]),
    (
        "find",
        [
            "Find in page",
            "Buscar en la página",
            "Rechercher dans la page",
            "Auf der Seite suchen",
            "بحث في الصفحة",
        ],
    ),
    (
        "clear_data",
        [
            "Clear browsing data",
            "Borrar datos de navegación",
            "Effacer les données de navigation",
            "Browserdaten löschen",
            "محو بيانات التصفح",
        ],
    ),
    (
        "clear_now",
        [
            "Clear now",
            "Borrar ahora",
            "Effacer",
            "Jetzt löschen",
            "محو الآن",
        ],
    ),
    (
        "cancel",
        ["Cancel", "Cancelar", "Annuler", "Abbrechen", "إلغاء"],
    ),
    ("ok", ["OK", "Aceptar", "OK", "OK", "حسنًا"]),
    (
        "page_dialog",
        [
            "Page dialog",
            "Diálogo de la página",
            "Boîte de dialogue de la page",
            "Seitendialog",
            "حوار الصفحة",
        ],
    ),
    ("ready", ["Ready", "Listo", "Prêt", "Bereit", "جاهز"]),
    (
        "language",
        ["Language", "Idioma", "Langue", "Sprache", "اللغة"],
    ),
    (
        "language_note",
        [
            "Main chrome is translated; deeper text falls back to English",
            "La interfaz principal está traducida; el resto vuelve al inglés",
            "L'interface principale est traduite ; le reste revient à l'anglais",
            "Die Hauptoberfläche ist übersetzt; Tieferes fällt auf Englisch zurück",
            "الواجهة الرئيسية مترجمة؛ والنصوص الأعمق تعود إلى الإنجليزية",
        ],
    ),
    (
        "reader_view",
        [
            "Reader view",
            "Vista de lectura",
            "Vue lecture",
            "Leseansicht",
            "عرض القراءة",
        ],
    ),
    (
        "reader_mode",
        [
            "Reader mode",
            "Modo de lectura",
            "Mode lecture",
            "Lesemodus",
            "وضع القراءة",
        ],
    ),
    (
        "close_reader",
        [
            "Close reader",
            "Cerrar lector",
            "Fermer le lecteur",
            "Leser schließen",
            "إغلاق القارئ",
        ],
    ),
    (
        "autofill_profile",
        [
            "Autofill profile",
            "Perfil de autocompletado",
            "Profil de remplissage auto",
            "Autofill-Profil",
            "ملف الملء التلقائي",
        ],
    ),
    (
        "print",
        ["Print", "Imprimir", "Imprimer", "Drucken", "طباعة"],
    ),
    (
        "print_pdf",
        [
            "Print / Save as PDF",
            "Imprimir / Guardar como PDF",
            "Imprimer / Enregistrer en PDF",
            "Drucken / Als PDF speichern",
            "طباعة / حفظ كـ PDF",
        ],
    ),
    (
        "save_pdf",
        [
            "Save as PDF",
            "Guardar como PDF",
            "Enregistrer en PDF",
            "Als PDF speichern",
            "حفظ كـ PDF",
        ],
    ),
    (
        "restore_tab",
        [
            "Restore closed tab",
            "Restaurar pestaña cerrada",
            "Restaurer l'onglet fermé",
            "Geschlossenen Tab wiederherstellen",
            "استعادة علامة التبويب المغلقة",
        ],
    ),
    (
        "close_others",
        [
            "Close other tabs",
            "Cerrar otras pestañas",
            "Fermer les autres onglets",
            "Andere Tabs schließen",
            "إغلاق علامات التبويب الأخرى",
        ],
    ),
    (
        "close_tab",
        [
            "Close tab",
            "Cerrar pestaña",
            "Fermer l'onglet",
            "Tab schließen",
            "إغلاق علامة التبويب",
        ],
    ),
    (
        "bookmark_this",
        [
            "Bookmark this page",
            "Marcar esta página",
            "Marquer cette page",
            "Diese Seite als Lesezeichen speichern",
            "إضافة هذه الصفحة إلى الإشارات",
        ],
    ),
    ("zoom", ["Zoom", "Zoom", "Zoom", "Zoom", "التكبير"]),
    (
        "find_placeholder",
        [
            "Find in page",
            "Buscar en la página",
            "Rechercher dans la page",
            "Auf der Seite suchen",
            "بحث في الصفحة",
        ],
    ),
    (
        "no_results",
        [
            "No results",
            "Sin resultados",
            "Aucun résultat",
            "Keine Ergebnisse",
            "لا توجد نتائج",
        ],
    ),
    (
        "no_matches",
        [
            "No matches",
            "Sin coincidencias",
            "Aucune correspondance",
            "Keine Treffer",
            "لا توجد مطابقات",
        ],
    ),
    (
        "next_match",
        [
            "Next match",
            "Coincidencia siguiente",
            "Correspondance suivante",
            "Nächster Treffer",
            "المطابقة التالية",
        ],
    ),
    (
        "prev_match",
        [
            "Previous match",
            "Coincidencia anterior",
            "Correspondance précédente",
            "Vorheriger Treffer",
            "المطابقة السابقة",
        ],
    ),
    (
        "close_find",
        [
            "Close find",
            "Cerrar búsqueda",
            "Fermer la recherche",
            "Suche schließen",
            "إغلاق البحث",
        ],
    ),
    (
        "match_case",
        [
            "Match case",
            "Distinguir mayúsculas",
            "Respecter la casse",
            "Groß-/Kleinschreibung beachten",
            "مطابقة حالة الأحرف",
        ],
    ),
    (
        "whole_word",
        [
            "Whole word",
            "Palabra completa",
            "Mot entier",
            "Ganzes Wort",
            "كلمة كاملة",
        ],
    ),
    (
        "clear_finished",
        [
            "Clear finished",
            "Borrar finalizadas",
            "Effacer les terminés",
            "Fertige löschen",
            "مسح المكتملة",
        ],
    ),
    (
        "clear_finished_downloads",
        [
            "Clear finished downloads",
            "Borrar descargas finalizadas",
            "Effacer les téléchargements terminés",
            "Fertige Downloads löschen",
            "مسح التنزيلات المكتملة",
        ],
    ),
    (
        "search",
        ["Search", "Buscar", "Rechercher", "Suchen", "بحث"],
    ),
    (
        "tracking_protection",
        [
            "Tracking protection",
            "Protección contra rastreo",
            "Protection contre le pistage",
            "Schutz vor Tracking",
            "الحماية من التتبع",
        ],
    ),
    (
        "https_only",
        [
            "HTTPS-only mode",
            "Modo solo HTTPS",
            "Mode HTTPS uniquement",
            "Nur-HTTPS-Modus",
            "وضع HTTPS فقط",
        ],
    ),
    (
        "clear_on_exit",
        [
            "Clear data on exit",
            "Borrar datos al salir",
            "Effacer les données à la sortie",
            "Daten beim Beenden löschen",
            "مسح البيانات عند الخروج",
        ],
    ),
    (
        "search_engine",
        [
            "Search engine",
            "Motor de búsqueda",
            "Moteur de recherche",
            "Suchmaschine",
            "محرك البحث",
        ],
    ),
    (
        "block_cookies",
        [
            "Block third-party cookies",
            "Bloquear cookies de terceros",
            "Bloquer les cookies tiers",
            "Cookies von Drittanbietern blockieren",
            "حظر ملفات تعريف ارتباط الطرف الثالث",
        ],
    ),
    (
        "do_not_track",
        [
            "Send Do Not Track",
            "Enviar «No rastrear»",
            "Envoyer « Ne pas me pister »",
            "Do Not Track senden",
            "إرسال عدم التتبع",
        ],
    ),
    (
        "remove_history",
        [
            "Remove from history",
            "Quitar del historial",
            "Retirer de l'historique",
            "Aus dem Verlauf entfernen",
            "إزالة من السجل",
        ],
    ),
    (
        "remove_bookmark",
        [
            "Remove bookmark",
            "Quitar marcador",
            "Retirer le signet",
            "Lesezeichen entfernen",
            "إزالة الإشارة المرجعية",
        ],
    ),
    (
        "pause_resume_download",
        [
            "Pause or resume download",
            "Pausar o reanudar descarga",
            "Mettre en pause ou reprendre le téléchargement",
            "Download pausieren oder fortsetzen",
            "إيقاف التنزيل مؤقتًا أو استئنافه",
        ],
    ),
    (
        "cancel_download",
        [
            "Cancel download",
            "Cancelar descarga",
            "Annuler le téléchargement",
            "Download abbrechen",
            "إلغاء التنزيل",
        ],
    ),
    (
        "restored_tab",
        [
            "Restored closed tab",
            "Pestaña cerrada restaurada",
            "Onglet fermé restauré",
            "Geschlossener Tab wiederhergestellt",
            "تمت استعادة علامة التبويب المغلقة",
        ],
    ),
    (
        "no_closed_tabs",
        [
            "No closed tabs to restore",
            "No hay pestañas cerradas para restaurar",
            "Aucun onglet fermé à restaurer",
            "Keine geschlossenen Tabs zum Wiederherstellen",
            "لا توجد علامات تبويب مغلقة لاستعادتها",
        ],
    ),
    ("theme", ["Theme", "Tema", "Thème", "Design", "المظهر"]),
    ("theme_light", ["Light", "Claro", "Clair", "Hell", "فاتح"]),
    ("theme_dark", ["Dark", "Oscuro", "Sombre", "Dunkel", "داكن"]),
    (
        "theme_glass",
        ["Glass", "Cristal", "Verre", "Glas", "زجاجي"],
    ),
    ("done", ["Done", "Listo", "Terminé", "Fertig", "تم"]),
    (
        "about_version",
        ["Version", "Versión", "Version", "Version", "الإصدار"],
    ),
    (
        "start_title",
        [
            "New tab",
            "Nueva pestaña",
            "Nouvel onglet",
            "Neuer Tab",
            "علامة تبويب جديدة",
        ],
    ),
];

fn catalog() -> MessageCatalog {
    let mut catalog = MessageCatalog::new("en");
    for (key, values) in STRINGS {
        for ((locale, _), value) in LANGUAGES.iter().zip(values.iter()) {
            catalog.add(locale, key, value);
        }
    }
    catalog.add_plural("en", "tabs", PluralCategory::One, "{count} tab");
    catalog.add_plural("en", "tabs", PluralCategory::Other, "{count} tabs");
    catalog.add_plural("es", "tabs", PluralCategory::One, "{count} pestaña");
    catalog.add_plural("es", "tabs", PluralCategory::Other, "{count} pestañas");
    catalog.add_plural("fr", "tabs", PluralCategory::One, "{count} onglet");
    catalog.add_plural("fr", "tabs", PluralCategory::Other, "{count} onglets");
    catalog.add_plural("de", "tabs", PluralCategory::One, "{count} Tab");
    catalog.add_plural("de", "tabs", PluralCategory::Other, "{count} Tabs");
    catalog.add_plural("ar", "tabs", PluralCategory::One, "علامة تبويب واحدة");
    catalog.add_plural("ar", "tabs", PluralCategory::Two, "علامتا تبويب");
    catalog.add_plural("ar", "tabs", PluralCategory::Few, "{count} علامات تبويب");
    catalog.add_plural("ar", "tabs", PluralCategory::Many, "{count} علامة تبويب");
    catalog.add_plural("ar", "tabs", PluralCategory::Other, "{count} علامة تبويب");
    catalog
}

/// Translate one chrome key for `locale` (English fallback).
pub fn tr(locale: &Locale, key: &str) -> String {
    catalog().format(locale, key, &[])
}

/// Pluralized tab count for the tab strip.
pub fn tabs_label(locale: &Locale, count: usize) -> String {
    catalog().format_plural(locale, "tabs", count as f64, &[])
}

/// Locale from an explicit tag, else `CRABBY_LANG`, else the
/// OS `LANG`, else English. Unsupported languages keep their
/// tag (catalog falls back to English; RTL still detected).
pub fn detect_locale(explicit: Option<&str>) -> Locale {
    if let Some(tag) = explicit {
        if !tag.trim().is_empty() {
            return Locale::parse(tag);
        }
    }
    for var in ["CRABBY_LANG", "LANG"] {
        if let Ok(value) = std::env::var(var) {
            let tag = value
                .split(['.', '@'])
                .next()
                .unwrap_or("")
                .replace('_', "-");
            if !tag.is_empty() && tag != "C" && tag != "POSIX" {
                return Locale::parse(&tag);
            }
        }
    }
    Locale::english()
}

/// Next language in the picker cycle after `current` tag.
pub fn next_language(current: &str) -> &'static str {
    let pos = LANGUAGES
        .iter()
        .position(|(id, _)| *id == current)
        .unwrap_or(0);
    LANGUAGES[(pos + 1) % LANGUAGES.len()].0
}

pub fn language_name(tag: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(id, _)| *id == tag)
        .map(|(_, name)| *name)
        .unwrap_or("English")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_translates_and_falls_back() {
        assert_eq!(tr(&Locale::parse("es"), "history"), "Historial");
        assert_eq!(tr(&Locale::parse("fr-CA"), "downloads"), "Téléchargements");
        assert_eq!(tr(&Locale::parse("pt"), "history"), "History");
        assert_eq!(tr(&Locale::parse("ar"), "settings"), "الإعدادات");
        assert!(Locale::parse("ar").is_rtl());
        assert!(!Locale::parse("de").is_rtl());
    }

    #[test]
    fn plural_tabs() {
        assert_eq!(tabs_label(&Locale::english(), 1), "1 tab");
        assert_eq!(tabs_label(&Locale::english(), 3), "3 tabs");
        assert_eq!(tabs_label(&Locale::parse("de"), 2), "2 Tabs");
    }

    #[test]
    fn leap1_keys_translate_fr_de_and_fall_back() {
        // New chrome keys: real fr/de text, not English copies.
        assert_eq!(tr(&Locale::parse("fr"), "reader_view"), "Vue lecture");
        assert_eq!(
            tr(&Locale::parse("de"), "print_pdf"),
            "Drucken / Als PDF speichern"
        );
        assert_eq!(
            tr(&Locale::parse("fr"), "clear_finished"),
            "Effacer les terminés"
        );
        assert_eq!(
            tr(&Locale::parse("de"), "tracking_protection"),
            "Schutz vor Tracking"
        );
        assert_eq!(tr(&Locale::parse("es"), "close_tab"), "Cerrar pestaña");
        assert_eq!(tr(&Locale::parse("ar"), "search_engine"), "محرك البحث");
        // English stays byte-identical to the pre-i18n chrome.
        assert_eq!(tr(&Locale::english(), "reader_view"), "Reader view");
        assert_eq!(tr(&Locale::english(), "zoom"), "Zoom");
        assert_eq!(tr(&Locale::english(), "find_placeholder"), "Find in page");
        // Unsupported locale falls back to English for new keys.
        assert_eq!(
            tr(&Locale::parse("pt"), "restore_tab"),
            "Restore closed tab"
        );
        assert_eq!(tr(&Locale::parse("pt"), "no_results"), "No results");
    }

    #[test]
    fn every_key_has_every_language() {
        for (key, values) in STRINGS {
            assert!(values.iter().all(|v| !v.is_empty()), "{key}");
        }
    }
}
