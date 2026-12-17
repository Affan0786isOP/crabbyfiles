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
        match s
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
        for key in ["CRABBY_RECOVERY_LOCALE", "LC_ALL", "LANG"] {
            if let Ok(v) = std::env::var(key) {
                if let Some(l) = Locale::parse(&v) {
                    return l;
                }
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
    }
}
