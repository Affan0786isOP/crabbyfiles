//! Backup UI strings: a small message catalog over foundation's
//! locale machinery (BCP-47-ish tags, fallback chain, CLDR
//! plural categories). English is the complete source catalog;
//! Spanish, German and French cover the same keys. Unknown
//! locales and missing keys fall back to English, never to a
//! raw key. Locale selection: `$CRABBY_BACKUP_LOCALE`, else
//! `$LANG`, else English. RTL locales are detected via
//! foundation; the layout itself is not yet mirrored (honest
//! limit, recorded in the README).

use foundation::i18n::{plural_category, Locale, PluralCategory};

pub use foundation::i18n::Locale as BackupLocale;

/// Every catalog key, so tests can prove each shipped locale
/// covers the full set.
pub const KEYS: &[&str] = &[
    "app.subtitle",
    "action.backup_now",
    "action.backup_demo",
    "action.run_demo",
    "action.verify",
    "action.restore_plan",
    "action.health",
    "action.new_job",
    "action.edit_job",
    "action.delete_job",
    "action.enable_job",
    "action.disable_job",
    "action.close",
    "action.cancel",
    "action.save",
    "action.cancel_backup",
    "badge.real_jobs",
    "badge.demo_data",
    "editor.new_title",
    "editor.edit_title",
    "editor.name",
    "editor.sources",
    "editor.sources_hint",
    "editor.destination",
    "editor.excludes",
    "editor.excludes_hint",
    "editor.schedule",
    "editor.schedule_hint",
    "editor.retention",
    "editor.retention_hint",
    "editor.enabled",
    "editor.delete",
    "editor.confirm_delete",
    "editor.delete_note",
    "status.job_saved",
    "status.job_deleted",
    "status.job_enabled",
    "status.job_disabled",
    "status.backing_up",
    "status.backup_cancelled",
    "jobs.count.one",
    "jobs.count.other",
    "files.count.one",
    "files.count.other",
];

fn catalog(language: &str, key: &str) -> Option<&'static str> {
    let table: &[(&str, &str)] = match language {
        "es" => ES,
        "de" => DE,
        "fr" => FR,
        _ => EN,
    };
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// Translate `key` for `locale`, substituting `{name}`-style
/// placeholders from `args`. Falls back through the locale
/// chain to English; an unknown key returns the key itself
/// (a programming error the completeness test catches).
pub fn tr(locale: &Locale, key: &str, args: &[(&str, &str)]) -> String {
    let mut template = None;
    for tag in locale.fallback_chain() {
        let language = tag.split('-').next().unwrap_or("en");
        if let Some(found) = catalog(language, key) {
            template = Some(found);
            break;
        }
    }
    let mut out = template.unwrap_or(key).to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// Pluralized count string (`jobs.count`, `files.count`) using
/// foundation's CLDR category for the locale language.
pub fn tr_count(locale: &Locale, base_key: &str, count: usize) -> String {
    let category = plural_category(&locale.language, count as f64);
    let suffix = match category {
        PluralCategory::One => "one",
        _ => "other",
    };
    let key = format!("{base_key}.{suffix}");
    let count_text = count.to_string();
    tr(locale, &key, &[("count", &count_text)])
}

/// Locale from the environment: `$CRABBY_BACKUP_LOCALE` wins,
/// then `$LANG` (`es_ES.UTF-8` -> `es-ES`), else English.
pub fn locale_from_env() -> Locale {
    if let Ok(tag) = std::env::var("CRABBY_BACKUP_LOCALE") {
        if !tag.trim().is_empty() {
            return Locale::parse(tag.trim());
        }
    }
    if let Ok(lang) = std::env::var("LANG") {
        let tag = lang.split('.').next().unwrap_or("").trim();
        if !tag.is_empty() && tag != "C" && tag != "POSIX" {
            return Locale::parse(tag);
        }
    }
    Locale::english()
}

const EN: &[(&str, &str)] = &[
    (
        "app.subtitle",
        "Local snapshots - incremental, verified, restorable, encrypted exports",
    ),
    ("action.backup_now", "Back up now"),
    ("action.backup_demo", "Back up now (demo)"),
    ("action.run_demo", "Run demo backup"),
    ("action.verify", "Verify snapshot"),
    ("action.restore_plan", "Restore plan..."),
    ("action.health", "Health / compare..."),
    ("action.new_job", "New job"),
    ("action.edit_job", "Edit job"),
    ("action.delete_job", "Delete job"),
    ("action.enable_job", "Enable"),
    ("action.disable_job", "Disable"),
    ("action.close", "Close"),
    ("action.cancel", "Cancel"),
    ("action.save", "Save job"),
    ("action.cancel_backup", "Cancel backup"),
    ("badge.real_jobs", "REAL JOBS"),
    ("badge.demo_data", "DEMO DATA"),
    ("editor.new_title", "New backup job"),
    ("editor.edit_title", "Edit backup job"),
    ("editor.name", "Name"),
    ("editor.sources", "Sources"),
    ("editor.sources_hint", "Paths separated by ;"),
    ("editor.destination", "Destination"),
    ("editor.excludes", "Excludes"),
    ("editor.excludes_hint", "Patterns separated by commas"),
    ("editor.schedule", "Schedule (UTC)"),
    (
        "editor.schedule_hint",
        "manual, hourly, daily HH:MM, weekly 0-6 HH:MM",
    ),
    ("editor.retention", "Retention"),
    ("editor.retention_hint", "keep-last or keep-last/keep-days"),
    ("editor.enabled", "Enabled"),
    ("editor.delete", "Delete job..."),
    ("editor.confirm_delete", "Confirm delete"),
    (
        "editor.delete_note",
        "Deleting removes the job only. Snapshots stay on disk.",
    ),
    ("status.job_saved", "Saved job {name}."),
    (
        "status.job_deleted",
        "Deleted job {name}. Its snapshots stay on disk.",
    ),
    ("status.job_enabled", "Enabled job {name}."),
    ("status.job_disabled", "Disabled job {name}."),
    ("status.backing_up", "Backing up {name}..."),
    (
        "status.backup_cancelled",
        "Backup of {name} cancelled; no snapshot was kept.",
    ),
    ("jobs.count.one", "{count} job"),
    ("jobs.count.other", "{count} jobs"),
    ("files.count.one", "{count} file"),
    ("files.count.other", "{count} files"),
];

const ES: &[(&str, &str)] = &[
    (
        "app.subtitle",
        "Instantáneas locales: incrementales, verificadas, restaurables, exportaciones cifradas",
    ),
    ("action.backup_now", "Copiar ahora"),
    ("action.backup_demo", "Copiar ahora (demo)"),
    ("action.run_demo", "Ejecutar copia demo"),
    ("action.verify", "Verificar instantánea"),
    ("action.restore_plan", "Plan de restauración..."),
    ("action.health", "Estado / comparar..."),
    ("action.new_job", "Nuevo trabajo"),
    ("action.edit_job", "Editar trabajo"),
    ("action.delete_job", "Eliminar trabajo"),
    ("action.enable_job", "Activar"),
    ("action.disable_job", "Desactivar"),
    ("action.close", "Cerrar"),
    ("action.cancel", "Cancelar"),
    ("action.save", "Guardar trabajo"),
    ("action.cancel_backup", "Cancelar copia"),
    ("badge.real_jobs", "TRABAJOS REALES"),
    ("badge.demo_data", "DATOS DEMO"),
    ("editor.new_title", "Nuevo trabajo de copia"),
    ("editor.edit_title", "Editar trabajo de copia"),
    ("editor.name", "Nombre"),
    ("editor.sources", "Orígenes"),
    ("editor.sources_hint", "Rutas separadas por ;"),
    ("editor.destination", "Destino"),
    ("editor.excludes", "Exclusiones"),
    ("editor.excludes_hint", "Patrones separados por comas"),
    ("editor.schedule", "Horario (UTC)"),
    (
        "editor.schedule_hint",
        "manual, hourly, daily HH:MM, weekly 0-6 HH:MM",
    ),
    ("editor.retention", "Retención"),
    ("editor.retention_hint", "últimas o últimas/días"),
    ("editor.enabled", "Activado"),
    ("editor.delete", "Eliminar trabajo..."),
    ("editor.confirm_delete", "Confirmar eliminación"),
    (
        "editor.delete_note",
        "Eliminar quita solo el trabajo. Las instantáneas quedan en disco.",
    ),
    ("status.job_saved", "Trabajo {name} guardado."),
    (
        "status.job_deleted",
        "Trabajo {name} eliminado. Sus instantáneas quedan en disco.",
    ),
    ("status.job_enabled", "Trabajo {name} activado."),
    ("status.job_disabled", "Trabajo {name} desactivado."),
    ("status.backing_up", "Copiando {name}..."),
    (
        "status.backup_cancelled",
        "Copia de {name} cancelada; no se guardó instantánea.",
    ),
    ("jobs.count.one", "{count} trabajo"),
    ("jobs.count.other", "{count} trabajos"),
    ("files.count.one", "{count} archivo"),
    ("files.count.other", "{count} archivos"),
];

const DE: &[(&str, &str)] = &[
    (
        "app.subtitle",
        "Lokale Snapshots - inkrementell, geprüft, wiederherstellbar, verschlüsselte Exporte",
    ),
    ("action.backup_now", "Jetzt sichern"),
    ("action.backup_demo", "Jetzt sichern (Demo)"),
    ("action.run_demo", "Demo-Sicherung starten"),
    ("action.verify", "Snapshot prüfen"),
    ("action.restore_plan", "Wiederherstellungsplan..."),
    ("action.health", "Zustand / Vergleich..."),
    ("action.new_job", "Neuer Job"),
    ("action.edit_job", "Job bearbeiten"),
    ("action.delete_job", "Job löschen"),
    ("action.enable_job", "Aktivieren"),
    ("action.disable_job", "Deaktivieren"),
    ("action.close", "Schließen"),
    ("action.cancel", "Abbrechen"),
    ("action.save", "Job speichern"),
    ("action.cancel_backup", "Sicherung abbrechen"),
    ("badge.real_jobs", "ECHTE JOBS"),
    ("badge.demo_data", "DEMO-DATEN"),
    ("editor.new_title", "Neuer Sicherungsjob"),
    ("editor.edit_title", "Sicherungsjob bearbeiten"),
    ("editor.name", "Name"),
    ("editor.sources", "Quellen"),
    ("editor.sources_hint", "Pfade durch ; getrennt"),
    ("editor.destination", "Ziel"),
    ("editor.excludes", "Ausschlüsse"),
    ("editor.excludes_hint", "Muster durch Kommas getrennt"),
    ("editor.schedule", "Zeitplan (UTC)"),
    (
        "editor.schedule_hint",
        "manual, hourly, daily HH:MM, weekly 0-6 HH:MM",
    ),
    ("editor.retention", "Aufbewahrung"),
    ("editor.retention_hint", "letzte oder letzte/Tage"),
    ("editor.enabled", "Aktiviert"),
    ("editor.delete", "Job löschen..."),
    ("editor.confirm_delete", "Löschen bestätigen"),
    (
        "editor.delete_note",
        "Löschen entfernt nur den Job. Snapshots bleiben auf der Platte.",
    ),
    ("status.job_saved", "Job {name} gespeichert."),
    (
        "status.job_deleted",
        "Job {name} gelöscht. Seine Snapshots bleiben auf der Platte.",
    ),
    ("status.job_enabled", "Job {name} aktiviert."),
    ("status.job_disabled", "Job {name} deaktiviert."),
    ("status.backing_up", "Sichere {name}..."),
    (
        "status.backup_cancelled",
        "Sicherung von {name} abgebrochen; kein Snapshot behalten.",
    ),
    ("jobs.count.one", "{count} Job"),
    ("jobs.count.other", "{count} Jobs"),
    ("files.count.one", "{count} Datei"),
    ("files.count.other", "{count} Dateien"),
];

const FR: &[(&str, &str)] = &[
    (
        "app.subtitle",
        "Instantanés locaux - incrémentaux, vérifiés, restaurables, exports chiffrés",
    ),
    ("action.backup_now", "Sauvegarder"),
    ("action.backup_demo", "Sauvegarder (demo)"),
    ("action.run_demo", "Lancer la demo"),
    ("action.verify", "Vérifier l'instantané"),
    ("action.restore_plan", "Plan de restauration..."),
    ("action.health", "État / comparer..."),
    ("action.new_job", "Nouvelle tâche"),
    ("action.edit_job", "Modifier la tâche"),
    ("action.delete_job", "Supprimer la tâche"),
    ("action.enable_job", "Activer"),
    ("action.disable_job", "Désactiver"),
    ("action.close", "Fermer"),
    ("action.cancel", "Annuler"),
    ("action.save", "Enregistrer"),
    ("action.cancel_backup", "Annuler la sauvegarde"),
    ("badge.real_jobs", "TÂCHES RÉELLES"),
    ("badge.demo_data", "DONNÉES DÉMO"),
    ("editor.new_title", "Nouvelle tâche de sauvegarde"),
    ("editor.edit_title", "Modifier la tâche de sauvegarde"),
    ("editor.name", "Nom"),
    ("editor.sources", "Sources"),
    ("editor.sources_hint", "Chemins séparés par ;"),
    ("editor.destination", "Destination"),
    ("editor.excludes", "Exclusions"),
    ("editor.excludes_hint", "Motifs séparés par des virgules"),
    ("editor.schedule", "Horaire (UTC)"),
    (
        "editor.schedule_hint",
        "manual, hourly, daily HH:MM, weekly 0-6 HH:MM",
    ),
    ("editor.retention", "Rétention"),
    ("editor.retention_hint", "dernières ou dernières/jours"),
    ("editor.enabled", "Activée"),
    ("editor.delete", "Supprimer la tâche..."),
    ("editor.confirm_delete", "Confirmer la suppression"),
    (
        "editor.delete_note",
        "La suppression retire la tâche seulement. Les instantanés restent sur le disque.",
    ),
    ("status.job_saved", "Tâche {name} enregistrée."),
    (
        "status.job_deleted",
        "Tâche {name} supprimée. Ses instantanés restent sur le disque.",
    ),
    ("status.job_enabled", "Tâche {name} activée."),
    ("status.job_disabled", "Tâche {name} désactivée."),
    ("status.backing_up", "Sauvegarde de {name}..."),
    (
        "status.backup_cancelled",
        "Sauvegarde de {name} annulée; aucun instantané conservé.",
    ),
    ("jobs.count.one", "{count} tâche"),
    ("jobs.count.other", "{count} tâches"),
    ("files.count.one", "{count} fichier"),
    ("files.count.other", "{count} fichiers"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shipped_locale_covers_every_key() {
        for language in ["en", "es", "de", "fr"] {
            for key in KEYS {
                assert!(catalog(language, key).is_some(), "{language} missing {key}");
            }
        }
        // No stray keys in any table.
        for table in [EN, ES, DE, FR] {
            for (key, _) in table {
                assert!(KEYS.contains(key), "stray key {key}");
            }
        }
    }

    #[test]
    fn fallback_and_placeholders_and_plurals() {
        let es_mx = Locale::parse("es-MX");
        assert_eq!(tr(&es_mx, "action.save", &[]), "Guardar trabajo");
        let unknown = Locale::parse("xx-YY");
        assert_eq!(tr(&unknown, "action.save", &[]), "Save job");
        assert_eq!(
            tr(&Locale::english(), "status.job_saved", &[("name", "Docs")]),
            "Saved job Docs."
        );
        assert_eq!(tr_count(&Locale::english(), "jobs.count", 1), "1 job");
        assert_eq!(tr_count(&Locale::english(), "jobs.count", 3), "3 jobs");
        assert_eq!(
            tr_count(&Locale::parse("de"), "files.count", 2),
            "2 Dateien"
        );
        assert!(Locale::parse("ar").is_rtl());
    }
}
