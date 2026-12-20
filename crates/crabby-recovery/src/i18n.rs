//! Recovery UI strings, En/Fr/De/Es. Labels only: model/detail
//! text from providers stays English (named limit in README).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    En,
    Fr,
    De,
    Es,
}

impl Locale {
    pub fn parse(s: &str) -> Option<Locale> {
        // Strip a codeset (".UTF-8") or modifier ("@euro")
        // suffix first: "de.UTF-8" and "fr@euro" name a
        // language just as "de_DE.UTF-8" does.
        let base = s.split(['.', '@']).next().unwrap_or("");
        match base
            .to_ascii_lowercase()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
        {
            "en" => Some(Locale::En),
            "fr" => Some(Locale::Fr),
            "de" => Some(Locale::De),
            "es" => Some(Locale::Es),
            _ => None,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::Fr => "fr",
            Locale::De => "de",
            Locale::Es => "es",
        }
    }
    pub fn from_env() -> Locale {
        Self::from_vars(
            std::env::var("CRABBY_RECOVERY_LOCALE").ok().as_deref(),
            std::env::var("LC_ALL").ok().as_deref(),
            std::env::var("LC_MESSAGES").ok().as_deref(),
            std::env::var("LANG").ok().as_deref(),
        )
    }

    /// Precedence: explicit override, then LC_ALL, then
    /// LC_MESSAGES (these are UI messages), then LANG — the
    /// POSIX category order.
    /// A set-but-unparseable LC_ALL (C, POSIX, an unsupported
    /// language) decides English — POSIX locale precedence says
    /// it overrides LANG, so falling through would resurrect a
    /// language the user explicitly turned off. An unparseable
    /// Crabby override is ignored in favour of the system vars.
    fn from_vars(
        override_: Option<&str>,
        lc_all: Option<&str>,
        lc_messages: Option<&str>,
        lang: Option<&str>,
    ) -> Locale {
        if let Some(l) = override_.and_then(Locale::parse) {
            return l;
        }
        for v in [lc_all, lc_messages, lang] {
            if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
                return Locale::parse(v).unwrap_or(Locale::En);
            }
        }
        Locale::En
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Points,
    Backup,
    Startup,
    Reset,
    Drive,
    Providers,
    Disabled,
    CreatePoint,
    RestoreSelected,
    PlanDrive,
    WriteDrive,
    ResetDisabled,
    Refresh,
    Close,
    ReadOnlyScan,
    SampleData,
    AuditEntries,
    Health,
    Recommendations,
    RetentionPlan,
    ExportInventory,
}

pub fn tr(locale: Locale, key: Key) -> &'static str {
    use Key::*;
    use Locale::*;
    match (locale, key) {
        (En, Points) => "Restore points",
        (Fr, Points) => "Points de restauration",
        (De, Points) => "Wiederherstellungspunkte",
        (Es, Points) => "Puntos de restauración",
        (En, Backup) => "Backup status",
        (Fr, Backup) => "État de la sauvegarde",
        (De, Backup) => "Sicherungsstatus",
        (Es, Backup) => "Estado de la copia",
        (En, Startup) => "Startup repair",
        (Fr, Startup) => "Réparation du démarrage",
        (De, Startup) => "Startreparatur",
        (Es, Startup) => "Reparación de inicio",
        (En, Reset) => "System reset",
        (Fr, Reset) => "Réinitialisation",
        (De, Reset) => "System zurücksetzen",
        (Es, Reset) => "Restablecer sistema",
        (En, Drive) => "Recovery drive",
        (Fr, Drive) => "Lecteur de récupération",
        (De, Drive) => "Wiederherstellungslaufwerk",
        (Es, Drive) => "Unidad de recuperación",
        (En, Providers) => "PROVIDERS",
        (Fr, Providers) => "FOURNISSEURS",
        (De, Providers) => "ANBIETER",
        (Es, Providers) => "PROVEEDORES",
        (En, Disabled) => "DISABLED",
        (Fr, Disabled) => "DÉSACTIVÉ",
        (De, Disabled) => "DEAKTIVIERT",
        (Es, Disabled) => "DESACTIVADO",
        (En, CreatePoint) => "Create restore point…",
        (Fr, CreatePoint) => "Créer un point…",
        (De, CreatePoint) => "Punkt erstellen…",
        (Es, CreatePoint) => "Crear punto…",
        (En, RestoreSelected) => "Restore selected",
        (Fr, RestoreSelected) => "Restaurer la sélection",
        (De, RestoreSelected) => "Auswahl wiederherstellen",
        (Es, RestoreSelected) => "Restaurar selección",
        (En, PlanDrive) => "Plan recovery drive…",
        (Fr, PlanDrive) => "Planifier le lecteur…",
        (De, PlanDrive) => "Laufwerk planen…",
        (Es, PlanDrive) => "Planificar unidad…",
        (En, WriteDrive) => "Write drive",
        (Fr, WriteDrive) => "Écrire le lecteur",
        (De, WriteDrive) => "Laufwerk schreiben",
        (Es, WriteDrive) => "Escribir unidad",
        (En, ResetDisabled) => "Reset (disabled)",
        (Fr, ResetDisabled) => "Réinitialiser (désactivé)",
        (De, ResetDisabled) => "Zurücksetzen (deaktiviert)",
        (Es, ResetDisabled) => "Restablecer (desactivado)",
        (En, Refresh) => "Refresh",
        (Fr, Refresh) => "Actualiser",
        (De, Refresh) => "Aktualisieren",
        (Es, Refresh) => "Actualizar",
        (En, Close) => "Close",
        (Fr, Close) => "Fermer",
        (De, Close) => "Schließen",
        (Es, Close) => "Cerrar",
        (En, ReadOnlyScan) => {
            "Read-only scan complete. Restore, reset and drive writes are disabled in this build."
        }
        (Fr, ReadOnlyScan) => {
            "Analyse en lecture seule terminée. Restauration, réinitialisation et écriture désactivées."
        }
        (De, ReadOnlyScan) => {
            "Nur-Lese-Prüfung fertig. Wiederherstellung, Zurücksetzen und Schreiben sind deaktiviert."
        }
        (Es, ReadOnlyScan) => {
            "Análisis de solo lectura completo. Restauración, restablecimiento y escritura desactivados."
        }
        (En, SampleData) => {
            "Sample data (--demo): not read from this machine. Destructive actions stay disabled."
        }
        (Fr, SampleData) => {
            "Données d'exemple (--demo) : pas lues sur cette machine. Actions destructives désactivées."
        }
        (De, SampleData) => {
            "Beispieldaten (--demo): nicht von diesem Rechner. Destruktive Aktionen bleiben deaktiviert."
        }
        (Es, SampleData) => {
            "Datos de ejemplo (--demo): no leídos de esta máquina. Acciones destructivas desactivadas."
        }
        (En, AuditEntries) => "audit entries",
        (Fr, AuditEntries) => "entrées d'audit",
        (De, AuditEntries) => "Audit-Einträge",
        (Es, AuditEntries) => "entradas de auditoría",
        (En, Health) => "Recovery health",
        (Fr, Health) => "Santé de la récupération",
        (De, Health) => "Wiederherstellungszustand",
        (Es, Health) => "Salud de recuperación",
        (En, Recommendations) => "Recommendations",
        (Fr, Recommendations) => "Recommandations",
        (De, Recommendations) => "Empfehlungen",
        (Es, Recommendations) => "Recomendaciones",
        (En, RetentionPlan) => "Retention plan",
        (Fr, RetentionPlan) => "Plan de rétention",
        (De, RetentionPlan) => "Aufbewahrungsplan",
        (Es, RetentionPlan) => "Plan de retención",
        (En, ExportInventory) => "Export inventory",
        (Fr, ExportInventory) => "Exporter l'inventaire",
        (De, ExportInventory) => "Inventar exportieren",
        (Es, ExportInventory) => "Exportar inventario",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locale_parse_and_strings() {
        assert_eq!(Locale::parse("fr_FR.UTF-8"), Some(Locale::Fr));
        assert_eq!(Locale::parse("de-DE"), Some(Locale::De));
        assert_eq!(Locale::parse("xx"), None);
        for l in [Locale::En, Locale::Fr, Locale::De, Locale::Es] {
            assert!(!tr(l, Key::Points).is_empty());
            assert_eq!(Locale::parse(l.code()), Some(l));
        }
        assert_ne!(tr(Locale::Fr, Key::Reset), tr(Locale::En, Key::Reset));
        // LC_ALL=C/POSIX overrides LANG instead of falling through.
        assert_eq!(
            Locale::from_vars(
                None,
                Some("C.UTF-8"),
                Some("fr_FR.UTF-8"),
                Some("fr_FR.UTF-8")
            ),
            Locale::En
        );
        assert_eq!(
            Locale::from_vars(None, Some("de_DE.UTF-8"), None, Some("fr_FR.UTF-8")),
            Locale::De
        );
        assert_eq!(
            Locale::from_vars(Some("es"), Some("de_DE.UTF-8"), None, None),
            Locale::Es
        );
        assert_eq!(
            Locale::from_vars(Some("bogus"), None, None, Some("fr_FR.UTF-8")),
            Locale::Fr
        );
        // LC_MESSAGES beats LANG; LC_ALL=C beats both.
        assert_eq!(
            Locale::from_vars(None, None, Some("fr_FR.UTF-8"), Some("de_DE.UTF-8")),
            Locale::Fr
        );
        assert_eq!(
            Locale::from_vars(None, Some("C"), Some("fr_FR.UTF-8"), None),
            Locale::En
        );
    }
}

#[cfg(test)]
mod proof49_tests {
    use super::*;

    #[test]
    fn proof49_locale_encoding_and_modifier_suffixes() {
        assert_eq!(Locale::parse("fr@euro"), Some(Locale::Fr));
        assert_eq!(Locale::parse("de.UTF-8"), Some(Locale::De));
        assert_eq!(Locale::parse("es_ES.UTF-8@valencia"), Some(Locale::Es));
        assert_eq!(Locale::parse("C.UTF-8"), None);
        assert_eq!(Locale::parse("fr\tevil"), None);
    }
}
