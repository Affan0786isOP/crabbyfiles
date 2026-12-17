//! Mail UI string catalog: English source strings with
//! Spanish, French and German translations for the window
//! chrome (header, folders, filters, reading-pane actions,
//! compose, smart panel, account switcher). Status/error
//! detail from the sync engine stays English for now and is
//! labelled as such in docs/CRABBY_MAIL.md — a partial catalog
//! that is honest beats machine-mangled error text.
//!
//! Locale resolution: `CRABBY_LOCALE`, then `LC_ALL`/`LANG`,
//! reduced to the primary language subtag. Unknown locales
//! fall back to English. No network, no files: the catalog is
//! compiled in, like the rest of the suite.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    En,
    Es,
    Fr,
    De,
}

impl Locale {
    pub fn from_tag(tag: &str) -> Locale {
        let primary = tag
            .split(['-', '_', '.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match primary.as_str() {
            "es" => Locale::Es,
            "fr" => Locale::Fr,
            "de" => Locale::De,
            _ => Locale::En,
        }
    }

    pub fn from_env() -> Locale {
        for var in ["CRABBY_LOCALE", "LC_ALL", "LANG"] {
            if let Ok(value) = std::env::var(var) {
                if !value.trim().is_empty() {
                    return Locale::from_tag(&value);
                }
            }
        }
        Locale::En
    }

    pub fn code(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::Es => "es",
            Locale::Fr => "fr",
            Locale::De => "de",
        }
    }
}

/// One catalog row: (key, en, es, fr, de).
const CATALOG: &[(&str, &str, &str, &str, &str)] = &[
    (
        "new_mail",
        "New mail",
        "Correo nuevo",
        "Nouveau message",
        "Neue E-Mail",
    ),
    (
        "sync_now",
        "Sync now",
        "Sincronizar",
        "Synchroniser",
        "Synchronisieren",
    ),
    (
        "syncing",
        "Syncing...",
        "Sincronizando...",
        "Synchronisation...",
        "Synchronisiert...",
    ),
    ("account", "Account", "Cuenta", "Compte", "Konto"),
    ("accounts", "Accounts", "Cuentas", "Comptes", "Konten"),
    (
        "add_account",
        "Add account",
        "Añadir cuenta",
        "Ajouter un compte",
        "Konto hinzufügen",
    ),
    (
        "edit_account",
        "Edit current account",
        "Editar cuenta actual",
        "Modifier le compte actuel",
        "Aktuelles Konto bearbeiten",
    ),
    (
        "search_mail",
        "Search mail",
        "Buscar correo",
        "Rechercher",
        "E-Mail suchen",
    ),
    ("folders", "FOLDERS", "CARPETAS", "DOSSIERS", "ORDNER"),
    ("inbox", "Inbox", "Recibidos", "Réception", "Posteingang"),
    ("outbox", "Outbox", "Salida", "Envoi", "Postausgang"),
    ("sent", "Sent", "Enviados", "Envoyés", "Gesendet"),
    ("drafts", "Drafts", "Borradores", "Brouillons", "Entwürfe"),
    ("trash", "Trash", "Papelera", "Corbeille", "Papierkorb"),
    ("spam", "Spam", "Spam", "Indésirables", "Spam"),
    ("archive", "Archive", "Archivo", "Archives", "Archiv"),
    ("all", "All", "Todo", "Tous", "Alle"),
    ("unread", "Unread", "No leídos", "Non lus", "Ungelesen"),
    ("flagged", "Flagged", "Marcados", "Marqués", "Markiert"),
    ("reply", "Reply", "Responder", "Répondre", "Antworten"),
    (
        "forward",
        "Forward",
        "Reenviar",
        "Transférer",
        "Weiterleiten",
    ),
    ("flag", "Flag", "Marcar", "Marquer", "Markieren"),
    (
        "to_inbox",
        "To Inbox",
        "A Recibidos",
        "Vers Réception",
        "In Posteingang",
    ),
    ("delete", "Delete", "Eliminar", "Supprimer", "Löschen"),
    (
        "confirm",
        "Confirm?",
        "¿Confirmar?",
        "Confirmer ?",
        "Bestätigen?",
    ),
    (
        "edit_draft",
        "Edit draft",
        "Editar borrador",
        "Modifier le brouillon",
        "Entwurf bearbeiten",
    ),
    (
        "mark_read",
        "Mark read",
        "Marcar leído",
        "Marquer lu",
        "Als gelesen",
    ),
    (
        "mark_unread",
        "Mark unread",
        "Marcar no leído",
        "Marquer non lu",
        "Als ungelesen",
    ),
    (
        "export_eml",
        "Export .eml",
        "Exportar .eml",
        "Exporter .eml",
        ".eml exportieren",
    ),
    (
        "export_mbox",
        "Export folder (mbox)",
        "Exportar carpeta (mbox)",
        "Exporter le dossier (mbox)",
        "Ordner exportieren (mbox)",
    ),
    (
        "import_mail",
        "Import .eml / mbox",
        "Importar .eml / mbox",
        "Importer .eml / mbox",
        ".eml / mbox importieren",
    ),
    (
        "unsubscribe",
        "Unsubscribe",
        "Cancelar suscripción",
        "Se désabonner",
        "Abmelden",
    ),
    ("accept", "Accept", "Aceptar", "Accepter", "Zusagen"),
    (
        "tentative",
        "Tentative",
        "Quizás",
        "Peut-être",
        "Vorbehaltlich",
    ),
    ("decline", "Decline", "Rechazar", "Refuser", "Absagen"),
    (
        "calendar_invite",
        "Calendar invite",
        "Invitación de calendario",
        "Invitation calendrier",
        "Kalendereinladung",
    ),
    (
        "smart_folders",
        "Smart folders & snooze",
        "Carpetas inteligentes",
        "Dossiers intelligents",
        "Intelligente Ordner",
    ),
    (
        "select_message",
        "Select a message to read it",
        "Selecciona un mensaje para leerlo",
        "Sélectionnez un message",
        "Nachricht zum Lesen auswählen",
    ),
    (
        "no_subject",
        "(no subject)",
        "(sin asunto)",
        "(sans objet)",
        "(kein Betreff)",
    ),
    (
        "demo_data",
        "Demo data - local only",
        "Datos de demostración - solo local",
        "Données démo - local uniquement",
        "Demodaten - nur lokal",
    ),
    ("light", "Light", "Claro", "Clair", "Hell"),
    ("dark", "Dark", "Oscuro", "Sombre", "Dunkel"),
    ("glass", "Glass", "Cristal", "Verre", "Glas"),
    ("discard", "Discard", "Descartar", "Ignorer", "Verwerfen"),
    (
        "save_draft",
        "Save draft",
        "Guardar borrador",
        "Enregistrer",
        "Entwurf speichern",
    ),
    (
        "queue_send",
        "Queue to send",
        "Poner en cola",
        "Mettre en file",
        "In Warteschlange",
    ),
    ("attach", "Attach", "Adjuntar", "Joindre", "Anhängen"),
    ("undo", "Undo", "Deshacer", "Annuler", "Rückgängig"),
    (
        "send_now",
        "Send now",
        "Enviar ahora",
        "Envoyer",
        "Jetzt senden",
    ),
    (
        "rules_toggle",
        "RULES - CLICK TO TOGGLE",
        "REGLAS - CLIC PARA CAMBIAR",
        "RÈGLES - CLIQUER POUR BASCULER",
        "REGELN - KLICKEN ZUM UMSCHALTEN",
    ),
    ("current", "current", "actual", "actuel", "aktuell"),
    ("close", "Close", "Cerrar", "Fermer", "Schließen"),
];

/// Translate a catalog key. Unknown keys return the key itself
/// so a missing row is visible in the UI and in tests, never a
/// blank label.
pub fn tr(locale: Locale, key: &'static str) -> &'static str {
    for (k, en, es, fr, de) in CATALOG {
        if *k == key {
            return match locale {
                Locale::En => en,
                Locale::Es => es,
                Locale::Fr => fr,
                Locale::De => de,
            };
        }
    }
    // Leak-free fallback: keys are &'static str literals at
    // every call site.
    key
}

/// Folder display name in the locale for system folders;
/// custom folder names are user data and pass through.
pub fn folder_label(locale: Locale, kind: crate::FolderKind, name: &str) -> String {
    use crate::FolderKind::*;
    let key = match kind {
        Inbox => "inbox",
        Outbox => "outbox",
        Sent => "sent",
        Drafts => "drafts",
        Trash => "trash",
        Spam => "spam",
        Archive => "archive",
        Custom => return name.to_string(),
    };
    tr(locale, key).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_tags_reduce_to_primary_language() {
        assert_eq!(Locale::from_tag("es-ES.UTF-8"), Locale::Es);
        assert_eq!(Locale::from_tag("fr_FR"), Locale::Fr);
        assert_eq!(Locale::from_tag("de"), Locale::De);
        assert_eq!(Locale::from_tag("ja-JP"), Locale::En);
        assert_eq!(Locale::from_tag(""), Locale::En);
    }

    #[test]
    fn catalog_is_complete_and_nonempty_in_every_locale() {
        for (key, en, es, fr, de) in CATALOG {
            assert!(
                !en.is_empty() && !es.is_empty() && !fr.is_empty() && !de.is_empty(),
                "{key}"
            );
            // English may equal the key ("current"); other
            // locales must have a real row (some legitimately
            // match English, e.g. "Spam").
            assert_eq!(tr(Locale::En, key), *en, "{key}");
        }
        assert_eq!(tr(Locale::Es, "new_mail"), "Correo nuevo");
        assert_eq!(tr(Locale::En, "missing_key"), "missing_key");
    }
}
