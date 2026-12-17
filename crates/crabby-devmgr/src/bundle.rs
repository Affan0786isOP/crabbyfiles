//! Whole-bundle additions: preferences persistence, i18n labels,
//! inventory export, and a semantic accessibility model.
//! Pure Rust, no dependencies. Honest limits: i18n covers chrome
//! labels only (device/driver names are OS data, never translated);
//! export is a point-in-time snapshot of live enumeration.

use crate::{category_counts, diagnose, Category, Device, Severity, Status};
use std::path::PathBuf;

// ---------- locale / i18n (chrome labels) ----------
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale { En, Fr, De, Es }
impl Locale {
    pub fn parse(s: &str) -> Option<Locale> {
        match s.to_ascii_lowercase().split(['-', '_']).next()? {
            "en" => Some(Locale::En), "fr" => Some(Locale::Fr),
            "de" => Some(Locale::De), "es" => Some(Locale::Es), _ => None,
        }
    }
    pub fn code(self) -> &'static str {
        match self { Locale::En => "en", Locale::Fr => "fr", Locale::De => "de", Locale::Es => "es" }
    }
    pub fn from_env() -> Locale {
        for k in ["CRABBY_LOCALE", "LANG", "LC_ALL"] {
            if let Ok(v) = std::env::var(k) { if let Some(l) = Locale::parse(&v) { return l; } }
        }
        Locale::En
    }
    pub fn tr(self, key: &str) -> &'static str {
        // (en, fr, de, es)
        let row = match key {
            "title" => ("Device Manager", "Gestionnaire de périphériques", "Geräte-Manager", "Administrador de dispositivos"),
            "search" => ("Search devices", "Rechercher des périphériques", "Geräte suchen", "Buscar dispositivos"),
            "refresh" => ("Refresh", "Actualiser", "Aktualisieren", "Actualizar"),
            "rescan" => ("Scan for hardware changes", "Rechercher le matériel", "Hardware suchen", "Buscar hardware"),
            "problems_only" => ("Problems only", "Problèmes uniquement", "Nur Probleme", "Solo problemas"),
            "export" => ("Export inventory", "Exporter l'inventaire", "Inventar exportieren", "Exportar inventario"),
            "enable" => ("Enable", "Activer", "Aktivieren", "Habilitar"),
            "disable" => ("Disable", "Désactiver", "Deaktivieren", "Deshabilitar"),
            "uninstall" => ("Uninstall", "Désinstaller", "Deinstallieren", "Desinstalar"),
            "update_driver" => ("Update driver", "Mettre à jour le pilote", "Treiber aktualisieren", "Actualizar controlador"),
            "properties" => ("Properties", "Propriétés", "Eigenschaften", "Propiedades"),
            "no_match" => ("No devices match your search or category.", "Aucun périphérique ne correspond.", "Keine Geräte entsprechen der Suche.", "Ningún dispositivo coincide."),
            "working" => ("Working", "Fonctionnel", "Funktioniert", "Funciona"),
            "no_driver" => ("No driver", "Aucun pilote", "Kein Treiber", "Sin controlador"),
            "disabled" => ("Disabled", "Désactivé", "Deaktiviert", "Deshabilitado"),
            "unknown" => ("Unknown", "Inconnu", "Unbekannt", "Desconocido"),
            "all_devices" => ("All devices", "Tous les périphériques", "Alle Geräte", "Todos los dispositivos"),
            _ => return leak_key(key),
        };
        match self { Locale::En => row.0, Locale::Fr => row.1, Locale::De => row.2, Locale::Es => row.3 }
    }
    pub fn category(self, c: Category) -> &'static str {
        if self == Locale::En { return c.short_label(); }
        let row = match c {
            Category::Processors => ("Processeurs", "Prozessoren", "Procesadores"),
            Category::Display => ("Affichage", "Anzeige", "Pantalla"),
            Category::Network => ("Réseau", "Netzwerk", "Red"),
            Category::Storage => ("Stockage", "Speicher", "Almacenamiento"),
            Category::Usb => ("USB", "USB", "USB"),
            Category::Input => ("Entrée", "Eingabe", "Entrada"),
            Category::Audio => ("Audio", "Audio", "Audio"),
            Category::Power => ("Alimentation", "Energie", "Energía"),
            Category::System => ("Système", "System", "Sistema"),
            Category::Firmware => ("Micrologiciel", "Firmware", "Firmware"),
            Category::Other => ("Autres", "Andere", "Otros"),
        };
        match self { Locale::Fr => row.0, Locale::De => row.1, Locale::Es => row.2, Locale::En => unreachable!() }
    }
    pub fn status(self, s: Status) -> &'static str {
        self.tr(match s { Status::Working => "working", Status::NoDriver => "no_driver", Status::Disabled => "disabled", Status::Unknown => "unknown" })
    }
}
fn leak_key(key: &str) -> &'static str {
    // Unknown keys surface verbatim (visible bug, not silent blank).
    Box::leak(key.to_string().into_boxed_str())
}

// ---------- preferences persistence ----------
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub theme: String, pub locale: Locale,
    pub category: Option<Category>, pub problems_only: bool,
}
impl Default for Prefs {
    fn default() -> Self { Self { theme: "glass".into(), locale: Locale::En, category: None, problems_only: false } }
}
impl Prefs {
    pub fn serialize(&self) -> String {
        format!("# crabby-devmgr preferences v1\ntheme={}\nlocale={}\ncategory={}\nproblems_only={}\n",
            self.theme, self.locale.code(),
            self.category.map(|c| c.short_label().to_ascii_lowercase()).unwrap_or_else(|| "all".into()),
            self.problems_only)
    }
    pub fn parse(text: &str) -> Prefs {
        let mut p = Prefs::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') { continue; }
            let Some((k, v)) = line.split_once('=') else { continue };
            match (k.trim(), v.trim()) {
                ("theme", v @ ("light" | "dark" | "glass")) => p.theme = v.into(),
                ("locale", v) => if let Some(l) = Locale::parse(v) { p.locale = l; },
                ("category", "all") => p.category = None,
                ("category", v) => p.category = Category::parse(v),
                ("problems_only", v) => p.problems_only = v == "true",
                _ => {}
            }
        }
        p
    }
    pub fn path_from_env() -> Option<PathBuf> {
        if let Ok(p) = std::env::var("CRABBY_DEVMGR_PREFS") { if !p.is_empty() { return Some(PathBuf::from(p)); } }
        let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("crabby/devmgr.conf"))
    }
    pub fn load() -> Prefs {
        Self::path_from_env().and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Prefs::parse(&t)).unwrap_or_default()
    }
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::path_from_env() else { return Ok(()) };
        if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
        let tmp = path.with_extension("conf.tmp");
        std::fs::write(&tmp, self.serialize())?;
        std::fs::rename(&tmp, &path)
    }
}

// ---------- problem filter / health ----------
pub fn is_problem(d: &Device) -> bool { diagnose(d).severity >= Severity::Warning }
pub fn problem_devices(devices: &[Device]) -> Vec<&Device> { devices.iter().filter(|d| is_problem(d)).collect() }

// ---------- export ----------
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}
pub fn export_csv(devices: &[Device]) -> String {
    let mut out = String::from("id,name,category,status,manufacturer,driver,bus,location,severity\n");
    for d in devices {
        let fields = [d.id.as_str(), &d.name, d.category.short_label(), d.status.short_label(),
            d.manufacturer.as_deref().unwrap_or(""), d.driver.as_deref().unwrap_or(""),
            &d.bus, &d.location, diagnose(d).severity.label()];
        out.push_str(&fields.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    out
}
pub fn export_text(devices: &[Device]) -> String {
    let problems = problem_devices(devices).len();
    let mut out = format!("Crabby Device Manager inventory\n{} devices, {} needing attention\n\n", devices.len(), problems);
    for (cat, n) in category_counts(devices) { out.push_str(&format!("{}: {n}\n", cat.label())); }
    out.push('\n');
    for d in devices { out.push_str(&format!("{}\n", d.summary())); }
    out
}

// ---------- accessibility model ----------
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct A11yNode { pub role: &'static str, pub label: String, pub selected: bool, pub level: usize }
pub fn accessibility_tree(devices: &[Device], category: Option<Category>, selected: Option<&str>, locale: Locale) -> Vec<A11yNode> {
    let mut out = vec![A11yNode { role: "window", label: locale.tr("title").into(), selected: false, level: 0 }];
    out.push(A11yNode { role: "searchbox", label: locale.tr("search").into(), selected: false, level: 1 });
    out.push(A11yNode { role: "treeitem", label: format!("{} ({})", locale.tr("all_devices"), devices.len()),
        selected: category.is_none(), level: 1 });
    for (cat, n) in category_counts(devices) {
        out.push(A11yNode { role: "treeitem", label: format!("{} ({n})", locale.category(cat)),
            selected: category == Some(cat), level: 1 });
    }
    for d in devices {
        if category.map_or(false, |c| c != d.category) { continue; }
        out.push(A11yNode { role: "listitem",
            label: format!("{}, {}, driver {}", d.name, locale.status(d.status), d.driver.as_deref().unwrap_or("none")),
            selected: selected == Some(d.id.as_str()), level: 2 });
    }
    out
}
pub fn announcement(d: &Device, locale: Locale) -> String {
    format!("{} — {}, {}", d.name, locale.status(d.status), diagnose(d).headline)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dev(id: &str, status: Status) -> Device {
        Device { id: id.into(), name: format!("Dev, \"{id}\""), category: Category::Network, status,
            manufacturer: Some("Acme".into()), driver: None, bus: "pci".into(),
            location: "PCI bus 0".into(), sysfs_path: None, properties: vec![] }
    }
    #[test] fn prefs_roundtrip_and_garbage() {
        let p = Prefs { theme: "dark".into(), locale: Locale::Fr, category: Some(Category::Usb), problems_only: true };
        assert_eq!(Prefs::parse(&p.serialize()), p);
        assert_eq!(Prefs::parse("junk\ntheme=neon\nlocale=xx\n"), Prefs::default());
    }
    #[test] fn i18n_labels_and_fallback() {
        assert_eq!(Locale::Fr.tr("title"), "Gestionnaire de périphériques");
        assert_eq!(Locale::De.category(Category::Network), "Netzwerk");
        assert_eq!(Locale::parse("fr-FR"), Some(Locale::Fr));
        assert_eq!(Locale::En.tr("no_such_key"), "no_such_key");
    }
    #[test] fn export_csv_escapes_and_text_counts() {
        let ds = vec![dev("pci:1", Status::NoDriver), dev("pci:2", Status::Working)];
        let csv = export_csv(&ds);
        assert!(csv.starts_with("id,name,"));
        assert!(csv.contains("\"Dev, \"\"pci:1\"\"\""), "{csv}");
        assert!(export_text(&ds).contains("2 devices"));
    }
    #[test] fn problems_and_a11y_tree() {
        let ds = vec![dev("pci:1", Status::NoDriver)];
        assert_eq!(problem_devices(&ds).len(), 1);
        let tree = accessibility_tree(&ds, None, Some("pci:1"), Locale::En);
        assert!(tree.iter().any(|n| n.role == "listitem" && n.selected));
        assert!(announcement(&ds[0], Locale::En).contains("No driver"));
    }
}
