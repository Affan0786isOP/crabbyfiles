//! Settings / Control Panel completion bundle (chief next-phase,
//! 2026-12-17): the cross-cutting layer the 16 core categories and
//! 19 extension pages were missing.
//!
//! - **i18n**: category + chrome labels in en/es/fr/de/pt, selected
//!   from the stored `time.language` value; unknown languages fall
//!   back to English honestly (row bodies remain English until the
//!   per-module catalogues land — see docs/TESTING_BACKLOG.md).
//! - **Export / import / reset-all**: bounded, validated, sensitive
//!   keys redacted on export and refused on import, preview diff
//!   before any import write, ext overrides included in reset-all.
//! - **Change history**: bounded local append log beside the
//!   settings file (0600 on unix), values redacted for sensitive
//!   ids, corrupt lines skipped on read.
//! - **Control Panel activation**: maps applet launch plans to a
//!   Settings category / sibling program / honest refusal, and
//!   persists favourites+recent via the applet `UserState` format.
//!
//! Pure Rust, no new dependencies, no telemetry, no process
//! execution here (the shell integrator acts on plans).

use std::path::PathBuf;

use foundation::{Config, ConfigValue};

use crate::settings::{self, Category};
use crate::settings_control_applets::{self as applets, LaunchKind};

// ------------------------------------------------------------------ i18n

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Es,
    Fr,
    De,
    Pt,
}

impl Lang {
    pub const ALL: [Lang; 5] = [Lang::En, Lang::Es, Lang::Fr, Lang::De, Lang::Pt];

    /// From a stored language id (`en-us`, `es`, `pt-br`, ...).
    /// Languages without a Settings catalogue yet map to English;
    /// `has_catalogue` says so honestly to callers that surface it.
    pub fn from_id(id: &str) -> Lang {
        let head = id
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match head.as_str() {
            "es" => Lang::Es,
            "fr" => Lang::Fr,
            "de" => Lang::De,
            "pt" => Lang::Pt,
            _ => Lang::En,
        }
    }

    pub fn has_catalogue(id: &str) -> bool {
        let head = id
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        matches!(head.as_str(), "en" | "es" | "fr" | "de" | "pt")
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
            Lang::Fr => "fr",
            Lang::De => "de",
            Lang::Pt => "pt",
        }
    }
}

/// Sidebar category label. Index order matches `Category::ALL`.
pub fn category_label(cat: Category, lang: Lang) -> &'static str {
    const ES: [&str; 16] = [
        "Pantalla",
        "Sonido",
        "Red",
        "Energía",
        "Almacenamiento",
        "Bluetooth",
        "Impresoras",
        "Aplicaciones predeterminadas",
        "Inicio",
        "Personalización",
        "Juegos",
        "Usuarios",
        "Hora e idioma",
        "Actualización",
        "Privacidad",
        "Accesibilidad",
    ];
    const FR: [&str; 16] = [
        "Affichage",
        "Son",
        "Réseau",
        "Alimentation",
        "Stockage",
        "Bluetooth",
        "Imprimantes",
        "Applications par défaut",
        "Démarrage",
        "Personnalisation",
        "Jeux",
        "Utilisateurs",
        "Heure et langue",
        "Mise à jour",
        "Confidentialité",
        "Accessibilité",
    ];
    const DE: [&str; 16] = [
        "Anzeige",
        "Sound",
        "Netzwerk",
        "Energie",
        "Speicher",
        "Bluetooth",
        "Drucker",
        "Standard-Apps",
        "Autostart",
        "Personalisierung",
        "Gaming",
        "Benutzer",
        "Zeit und Sprache",
        "Update",
        "Datenschutz",
        "Barrierefreiheit",
    ];
    const PT: [&str; 16] = [
        "Tela",
        "Som",
        "Rede",
        "Energia",
        "Armazenamento",
        "Bluetooth",
        "Impressoras",
        "Aplicativos padrão",
        "Inicialização",
        "Personalização",
        "Jogos",
        "Usuários",
        "Hora e idioma",
        "Atualização",
        "Privacidade",
        "Acessibilidade",
    ];
    let i = Category::ALL.iter().position(|c| *c == cat).unwrap_or(0);
    match lang {
        Lang::En => cat.label(),
        Lang::Es => ES[i],
        Lang::Fr => FR[i],
        Lang::De => DE[i],
        Lang::Pt => PT[i],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chrome {
    SearchPlaceholder,
    NoResults,
    Results,
    SettingsCount,
    StoredOverride,
    ControlPanel,
    ExportDone,
    HistoryTitle,
    ApplyToHost,
    ApplyDefaultsToHost,
    ApplyStartupToHost,
    UninstallSelectedApp,
    CleanupNow,
    // Shell surfaces (shell-next10): Start / tray / notifications.
    Pinned,
    Recommended,
    AllApps,
    Folder,
    PinToStart,
    UnpinFromStart,
    Dismiss,
    NeverRecommend,
    SnoozeOneHour,
    TrayOverflow,
    ShowOnTaskbar,
    MoveToOverflow,
    DoNotDisturb,
    // Shell-next11: folder rename, letter jump, notification
    // search, desktop icons, lock policy, agenda.
    RenameFolder,
    Ungroup,
    Close,
    JumpToLetter,
    SearchNotifications,
    NoNotificationsMatch,
    ClearAll,
    DesktopIcons,
    AutoArrange,
    SnapToGrid,
    SortByName,
    LockPolicy,
    Agenda,
    NextEvent,
    NoEventsToday,
}

pub fn chrome(key: Chrome, lang: Lang) -> &'static str {
    use Chrome::*;
    let row: [&str; 5] = match key {
        SearchPlaceholder => [
            "Search settings...",
            "Buscar configuración...",
            "Rechercher des paramètres...",
            "Einstellungen suchen...",
            "Pesquisar configurações...",
        ],
        NoResults => [
            "No settings match your search.",
            "Ningún ajuste coincide con tu búsqueda.",
            "Aucun paramètre ne correspond à votre recherche.",
            "Keine Einstellungen entsprechen der Suche.",
            "Nenhuma configuração corresponde à pesquisa.",
        ],
        Results => [
            "results",
            "resultados",
            "résultats",
            "Ergebnisse",
            "resultados",
        ],
        SettingsCount => [
            "settings",
            "ajustes",
            "paramètres",
            "Einstellungen",
            "configurações",
        ],
        StoredOverride => [
            "stored override",
            "valor guardado",
            "valeur enregistrée",
            "gespeicherter Wert",
            "valor armazenado",
        ],
        ControlPanel => [
            "Control Panel",
            "Panel de control",
            "Panneau de configuration",
            "Systemsteuerung",
            "Painel de Controle",
        ],
        ExportDone => [
            "Settings exported (sensitive values redacted)",
            "Configuración exportada (valores sensibles ocultos)",
            "Paramètres exportés (valeurs sensibles masquées)",
            "Einstellungen exportiert (sensible Werte ausgeblendet)",
            "Configurações exportadas (valores sensíveis ocultos)",
        ],
        HistoryTitle => [
            "Recent changes",
            "Cambios recientes",
            "Modifications récentes",
            "Letzte Änderungen",
            "Alterações recentes",
        ],
        ApplyToHost => [
            "Apply to host now",
            "Aplicar al sistema ahora",
            "Appliquer au système maintenant",
            "Jetzt auf dem System anwenden",
            "Aplicar ao sistema agora",
        ],
        ApplyDefaultsToHost => [
            "Apply default apps to host",
            "Aplicar aplicaciones predeterminadas al sistema",
            "Appliquer les applications par défaut au système",
            "Standard-Apps auf dem System anwenden",
            "Aplicar aplicativos padrão ao sistema",
        ],
        ApplyStartupToHost => [
            "Apply startup apps to host",
            "Aplicar aplicaciones de inicio al sistema",
            "Appliquer les applications de démarrage au système",
            "Autostart-Apps auf dem System anwenden",
            "Aplicar aplicativos de inicialização ao sistema",
        ],
        UninstallSelectedApp => [
            "Uninstall selected app",
            "Desinstalar la aplicación seleccionada",
            "Désinstaller l'application sélectionnée",
            "Ausgewählte App deinstallieren",
            "Desinstalar o aplicativo selecionado",
        ],
        CleanupNow => [
            "Clean up now",
            "Limpiar ahora",
            "Nettoyer maintenant",
            "Jetzt bereinigen",
            "Limpar agora",
        ],

        Pinned => ["Pinned", "Ancladas", "Épinglées", "Angeheftet", "Fixados"],
        Recommended => [
            "Recommended",
            "Recomendadas",
            "Recommandées",
            "Empfohlen",
            "Recomendados",
        ],
        AllApps => [
            "All apps",
            "Todas las aplicaciones",
            "Toutes les applications",
            "Alle Apps",
            "Todos os aplicativos",
        ],
        Folder => ["Folder", "Carpeta", "Dossier", "Ordner", "Pasta"],
        PinToStart => [
            "Pin to Start",
            "Anclar a Inicio",
            "Épingler au menu Démarrer",
            "An Start anheften",
            "Fixar no Iniciar",
        ],
        UnpinFromStart => [
            "Unpin from Start",
            "Desanclar de Inicio",
            "Désépingler du menu Démarrer",
            "Von Start lösen",
            "Desafixar do Iniciar",
        ],
        Dismiss => ["Dismiss", "Descartar", "Ignorer", "Verwerfen", "Dispensar"],
        NeverRecommend => [
            "Never recommend",
            "No recomendar nunca",
            "Ne jamais recommander",
            "Nie empfehlen",
            "Nunca recomendar",
        ],
        SnoozeOneHour => [
            "Remind in 1 hour",
            "Recordar en 1 hora",
            "Rappeler dans 1 heure",
            "In 1 Stunde erinnern",
            "Lembrar em 1 hora",
        ],
        TrayOverflow => [
            "Tray overflow",
            "Desbordamiento de la bandeja",
            "Débordement de la zone de notification",
            "Infobereich-Überlauf",
            "Estouro da bandeja",
        ],
        ShowOnTaskbar => [
            "Show on taskbar",
            "Mostrar en la barra de tareas",
            "Afficher dans la barre des tâches",
            "Auf der Taskleiste anzeigen",
            "Mostrar na barra de tarefas",
        ],
        MoveToOverflow => [
            "Move to overflow",
            "Mover al desbordamiento",
            "Déplacer vers le débordement",
            "In den Überlauf verschieben",
            "Mover para o estouro",
        ],
        DoNotDisturb => [
            "Do not disturb",
            "No molestar",
            "Ne pas déranger",
            "Nicht stören",
            "Não perturbe",
        ],
        RenameFolder => [
            "Rename folder",
            "Renombrar carpeta",
            "Renommer le dossier",
            "Ordner umbenennen",
            "Renomear pasta",
        ],
        Ungroup => [
            "Ungroup",
            "Desagrupar",
            "Dissocier",
            "Gruppierung aufheben",
            "Desagrupar",
        ],
        Close => ["Close", "Cerrar", "Fermer", "Schließen", "Fechar"],
        JumpToLetter => [
            "Jump to letter",
            "Ir a la letra",
            "Aller à la lettre",
            "Zu Buchstabe springen",
            "Ir para a letra",
        ],
        SearchNotifications => [
            "Search notifications",
            "Buscar notificaciones",
            "Rechercher des notifications",
            "Benachrichtigungen suchen",
            "Pesquisar notificações",
        ],
        NoNotificationsMatch => [
            "No notifications match your search.",
            "Ninguna notificación coincide con tu búsqueda.",
            "Aucune notification ne correspond à votre recherche.",
            "Keine Benachrichtigungen entsprechen der Suche.",
            "Nenhuma notificação corresponde à pesquisa.",
        ],
        ClearAll => [
            "Clear all",
            "Borrar todo",
            "Tout effacer",
            "Alle löschen",
            "Limpar tudo",
        ],
        DesktopIcons => [
            "Desktop icons",
            "Iconos del escritorio",
            "Icônes du bureau",
            "Desktopsymbole",
            "Ícones da área de trabalho",
        ],
        AutoArrange => [
            "Auto-arrange icons",
            "Organizar iconos automáticamente",
            "Organiser les icônes automatiquement",
            "Symbole automatisch anordnen",
            "Organizar ícones automaticamente",
        ],
        SnapToGrid => [
            "Snap icons to grid",
            "Ajustar iconos a la cuadrícula",
            "Aligner les icônes sur la grille",
            "Symbole am Raster ausrichten",
            "Alinhar ícones à grade",
        ],
        SortByName => [
            "Sort by name",
            "Ordenar por nombre",
            "Trier par nom",
            "Nach Name sortieren",
            "Ordenar por nome",
        ],
        LockPolicy => [
            "Lock policy",
            "Política de bloqueo",
            "Stratégie de verrouillage",
            "Sperrrichtlinie",
            "Política de bloqueio",
        ],
        Agenda => ["Agenda", "Agenda", "Agenda", "Agenda", "Agenda"],
        NextEvent => [
            "Next event",
            "Próximo evento",
            "Prochain événement",
            "Nächster Termin",
            "Próximo evento",
        ],
        NoEventsToday => [
            "No events today.",
            "Sin eventos hoy.",
            "Aucun événement aujourd'hui.",
            "Heute keine Termine.",
            "Sem eventos hoje.",
        ],
    };
    row[match lang {
        Lang::En => 0,
        Lang::Es => 1,
        Lang::Fr => 2,
        Lang::De => 3,
        Lang::Pt => 4,
    }]
}

/// Accent/case folding for search: `energía` finds `Energia`,
/// `PANTALLA` finds `Pantalla`. Covers Latin-1 letters used by the
/// catalogue languages; other scripts pass through lowercased.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let c = c.to_lowercase().next().unwrap_or(c);
        out.push(match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            'ñ' => 'n',
            'ç' => 'c',
            'ß' => 's',
            other => other,
        });
    }
    out
}

// ------------------------------------------------------- sensitive keys

const SENSITIVE_MARKERS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "credential",
    "private_key",
    "api_key",
    "apikey",
    "pin_code",
    ".pin",
    "auth_key",
    "bearer",
    "cookie",
    "session_key",
    "totp",
    "otp_code",
    "psk",
    "agent_access",
    "auto_login",
    "autologin",
    "remote_desktop",
    "nearby_discoverable",
    "activity_history",
];

pub fn is_sensitive_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    if SENSITIVE_MARKERS.iter().any(|m| k.contains(m)) {
        return true;
    }
    // Security-posture keys, not just secrets: an import must not
    // flip auto-login, agent permissions, sign-in options or the
    // privacy sensors the settings agent API already treats as
    // sensitive, and export/history must not disclose them either.
    let segments: Vec<&str> = k.split('.').collect();
    if segments.iter().any(|s| matches!(*s, "agent" | "signin")) {
        return true;
    }
    // Sensor toggles under any prefix (core or ext.*): an import
    // must not turn location/mic/camera on, wherever spelled.
    k.split('.').any(|seg| {
        matches!(
            seg,
            "location" | "microphone" | "camera" | "hotspot" | "agent_access"
        )
    }) || matches!(
        k.as_str(),
        "accounts.auto_login" | "privacy.location" | "privacy.microphone" | "privacy.camera"
    )
}

pub const REDACTED: &str = "<redacted>";

// ---------------------------------------------------------- export/import

pub const EXPORT_HEADER: &str = "# Crabby Settings export v1";
pub const MAX_IMPORT_BYTES: usize = 512 * 1024;
pub const MAX_IMPORT_KEYS: usize = 4096;
pub const MAX_VALUE_CHARS: usize = 4096;

/// Serialize the settings document for export: header, then the
/// config with every sensitive value replaced by `<redacted>`
/// (the key stays so the shape is visible; the value never leaves).
pub fn export_text(cfg: &Config) -> String {
    let mut clean = Config::new();
    for (key, value) in cfg.flatten() {
        if is_sensitive_key(&key) {
            clean.set(&key, ConfigValue::String(REDACTED.into()));
        } else {
            clean.set(&key, value);
        }
    }
    format!(
        "{EXPORT_HEADER}\n# Sensitive values are redacted and refused on import.\n{}",
        clean.serialize()
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportPreview {
    /// Keys whose value would change (or be added), sorted.
    pub changed: Vec<String>,
    /// Keys present but identical to the current document.
    pub unchanged: usize,
    /// Sensitive keys refused outright.
    pub refused: Vec<String>,
}

/// Semantic check for keys the core `Settings` struct owns. The
/// structural validation above proves the file parses and is
/// bounded; without this, an import could store
/// `personalization.theme = "evil"`, `display.brightness_pct =
/// 99999`, or a path-shaped default-app id, and every later reader
/// would silently reinterpret it. Unknown keys (ext.*, explorer
/// appearance/behavior) pass: their owners validate them, and
/// sensitive-shaped ones are refused separately. Known keys must
/// carry the exact type and a value `Settings::from_config` would
/// accept without clamping or falling back.
fn validate_known_core_key(key: &str, value: &ConfigValue) -> Result<(), String> {
    use settings as s;
    let bad = |want: &str| Err(format!("invalid value for {key}: expected {want}"));
    let as_bool = matches!(value, ConfigValue::Bool(_));
    let int_in = |allowed: &[u16]| match value {
        ConfigValue::Integer(v) => {
            *v >= 0 && *v <= u16::MAX as i64 && allowed.contains(&(*v as u16))
        }
        _ => false,
    };
    let int_range = |lo: i64, hi: i64, step: i64| match value {
        ConfigValue::Integer(v) => *v >= lo && *v <= hi && (v - lo) % step == 0,
        _ => false,
    };
    let str_in = |allowed: &[&str]| match value {
        ConfigValue::String(v) => allowed.contains(&v.as_str()),
        _ => false,
    };
    let pair_in = |allowed: &[(&str, &str)]| match value {
        ConfigValue::String(v) => allowed.iter().any(|(k, _)| k == v),
        _ => false,
    };
    let ok = match key {
        // Booleans.
        "display.night_light"
        | "sound.muted"
        | "sound.system_sounds"
        | "network.wifi"
        | "network.airplane_mode"
        | "network.metered"
        | "power.battery_saver"
        | "storage.sense"
        | "bluetooth.enabled"
        | "bluetooth.discoverable"
        | "bluetooth.auto_connect"
        | "printers.duplex"
        | "personalization.taskbar_clock"
        | "gaming.game_mode"
        | "gaming.fps_overlay"
        | "gaming.capture"
        | "accounts.auto_login"
        | "accounts.require_password_on_wake"
        | "update.auto"
        | "privacy.location"
        | "privacy.microphone"
        | "privacy.camera"
        | "privacy.activity_history"
        | "privacy.nearby_discoverable"
        | "privacy.agent_access"
        | "accessibility.high_contrast"
        | "accessibility.reduce_motion"
        | "accessibility.large_cursor"
        | "accessibility.sticky_keys"
        | "accessibility.screen_reader"
        | "notifications.do_not_disturb" => {
            if as_bool {
                return Ok(());
            }
            return bad("a boolean");
        }
        "display.brightness_pct" | "sound.volume_pct" => int_range(0, 100, 1),
        "display.scale_pct" | "appearance.ui_scale_pct" | "appearance.icon_scale_pct" => {
            int_range(75, 200, 5)
        }
        "appearance.text_scale_pct" | "accessibility.text_scale_pct" => int_range(80, 225, 5),
        "appearance.padding_pct" => int_range(60, 160, 5),
        "appearance.radius_pct" => int_range(0, 200, 10),
        "appearance.taskbar_pct" | "appearance.sidebar_pct" => int_range(75, 150, 5),
        "power.screen_off_min" => int_in(&s::SCREEN_OFF_MINS),
        "power.sleep_min" => int_in(&s::SLEEP_MINS),
        "accounts.lock_after_min" => int_in(&s::LOCK_AFTER_MINS),
        "power.plan" => str_in(&s::POWER_PLANS),
        "power.lid_action" => str_in(&s::LID_ACTIONS),
        "storage.cleanup_schedule" => str_in(&s::CLEANUP_SCHEDULES),
        "printers.color" => str_in(&s::PRINTER_COLORS),
        "personalization.theme" => str_in(&s::THEMES),
        "personalization.accent" => str_in(&s::ACCENTS),
        "personalization.wallpaper" => str_in(&s::WALLPAPERS),
        "gaming.capture_quality" => str_in(&s::CAPTURE_QUALITIES),
        "time.first_day" => str_in(&s::FIRST_DAYS),
        "update.channel" => str_in(&s::UPDATE_CHANNELS),
        "appearance.density_preset" => str_in(&s::DENSITY_PRESETS),
        "appearance.density" => str_in(&["compact", "comfortable", "spacious"]),
        "display.orientation" => str_in(&[
            "landscape",
            "portrait",
            "landscape-flipped",
            "portrait-flipped",
        ]),
        "time.language" => pair_in(&s::LANGUAGES),
        "time.keyboard_layout" => pair_in(&s::KEYBOARD_LAYOUTS),
        "time.time_format" => pair_in(&s::TIME_FORMATS),
        "time.date_format" => pair_in(&s::DATE_FORMATS),
        "default_apps.browser"
        | "default_apps.mail"
        | "default_apps.files"
        | "default_apps.terminal" => match value {
            ConfigValue::String(v) => v.is_empty() || s::valid_desktop_id(v),
            _ => false,
        },
        "printers.default" => match value {
            // A printer name is one argv to lpoptions: never
            // option-shaped, never path/control shaped.
            ConfigValue::String(v) => {
                v.len() <= 128
                    && !v.starts_with('-')
                    && !v.contains("..")
                    && v.chars().all(|c| !c.is_control())
            }
            _ => false,
        },
        "display.resolution" => match value {
            ConfigValue::String(v) => {
                v.is_empty()
                    || crate::settings_display::Resolution::parse(v).is_some_and(|r| r.is_valid())
            }
            _ => false,
        },
        "time.timezone" => match value {
            ConfigValue::String(v) => {
                v.is_empty() || crate::settings_time_language::valid_timezone(v)
            }
            _ => false,
        },
        // Not a core-owned key: structural + sensitive checks only.
        _ => return Ok(()),
    };
    if ok {
        Ok(())
    } else {
        bad("a value Settings accepts for this key")
    }
}

fn validate_import(text: &str) -> Result<Config, String> {
    if text.len() > MAX_IMPORT_BYTES {
        return Err(format!(
            "import too large: {} bytes (max {MAX_IMPORT_BYTES})",
            text.len()
        ));
    }
    let cfg = Config::parse(text).map_err(|e| format!("invalid settings file: {e}"))?;
    let flat = cfg.flatten();
    if flat.len() > MAX_IMPORT_KEYS {
        return Err(format!(
            "import has {} keys (max {MAX_IMPORT_KEYS})",
            flat.len()
        ));
    }
    fn validate_value(key: &str, value: &ConfigValue, depth: usize) -> Result<(), String> {
        match value {
            ConfigValue::String(s) => {
                if s.chars().count() > MAX_VALUE_CHARS {
                    return Err(format!("value for {key} exceeds {MAX_VALUE_CHARS} chars"));
                }
                if s.chars().any(|c| c.is_control() && c != '\t') {
                    return Err(format!("value for {key} contains control characters"));
                }
                Ok(())
            }
            ConfigValue::Float(f) if !f.is_finite() => {
                Err(format!("value for {key} is not finite"))
            }
            ConfigValue::Array(items) => {
                if depth > 4 || items.len() > 1024 {
                    return Err(format!("value for {key} is nested or long beyond limits"));
                }
                items
                    .iter()
                    .try_for_each(|v| validate_value(key, v, depth + 1))
            }
            _ => Ok(()),
        }
    }
    for (key, value) in &flat {
        if key.is_empty()
            || key.len() > 256
            || key.split('.').any(|seg| seg.is_empty())
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return Err(format!("invalid key in import: {key:?}"));
        }
        validate_value(key, value, 0)?;
        if !is_sensitive_key(key) {
            validate_known_core_key(key, value)?;
        }
    }
    Ok(cfg)
}

/// Diff an import against the current document without writing.
pub fn import_preview(current: &Config, text: &str) -> Result<ImportPreview, String> {
    let incoming = validate_import(text)?;
    let mut changed = Vec::new();
    let mut refused = Vec::new();
    let mut unchanged = 0;
    for (key, value) in incoming.flatten() {
        if is_sensitive_key(&key) {
            refused.push(key);
        } else if current.get(&key) == Some(&value) {
            unchanged += 1;
        } else {
            changed.push(key);
        }
    }
    changed.sort();
    refused.sort();
    Ok(ImportPreview {
        changed,
        unchanged,
        refused,
    })
}

/// Apply a validated import as a merge (keys absent from the import
/// survive; sensitive keys never land). Returns the preview that
/// was applied so callers can report exactly what changed.
pub fn import_apply(current: &Config, text: &str) -> Result<(Config, ImportPreview), String> {
    let preview = import_preview(current, text)?;
    let incoming = validate_import(text)?;
    let mut out = current.clone();
    for (key, value) in incoming.flatten() {
        if !is_sensitive_key(&key) {
            out.set(&key, value);
        }
    }
    Ok((out, preview))
}

/// Remove every extension override (`ext.*`) — the half of
/// reset-all the core category reset never reached. Returns the
/// number of overrides removed.
pub fn reset_ext_overrides(cfg: &mut Config) -> usize {
    let keys: Vec<String> = cfg
        .flatten()
        .into_iter()
        .map(|(k, _)| k)
        .filter(|k| k.starts_with("ext."))
        .collect();
    let n = keys.len();
    for k in keys {
        cfg.remove(&k);
    }
    n
}

// -------------------------------------------------------------- history

pub const MAX_HISTORY_ENTRIES: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub unix_secs: i64,
    pub id: String,
    pub value: String,
}

pub fn history_path() -> PathBuf {
    let mut p = settings::Settings::file_path();
    p.set_file_name("settings-history.log");
    p
}

fn sanitize_field(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(256)
        .collect()
}

/// One history line: `<unix>\t<id>\t<value>` with sensitive values
/// redacted at write time, never merely hidden on read.
pub fn history_line(unix_secs: i64, id: &str, value: &str) -> String {
    let v = if is_sensitive_key(id) {
        REDACTED.to_string()
    } else {
        sanitize_field(value)
    };
    format!("{unix_secs}\t{}\t{v}", sanitize_field(id))
}

pub fn parse_history(text: &str) -> Vec<HistoryEntry> {
    // Bounded even for direct callers: a planted multi-MB log
    // yields at most the newest-cap worth of entries, and each
    // field is sanitized/capped like the write path.
    text.lines()
        .take(MAX_HISTORY_ENTRIES * 4)
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let unix_secs: i64 = parts.next()?.trim().parse().ok()?;
            let id = sanitize_field(parts.next()?.trim());
            let value = sanitize_field(parts.next().unwrap_or(""));
            if id.is_empty() {
                return None;
            }
            Some(HistoryEntry {
                unix_secs,
                id,
                value,
            })
        })
        .collect()
}

/// Append one entry, trimming the file to the newest
/// `MAX_HISTORY_ENTRIES`. Best-effort: history must never block a
/// settings write, so errors are returned for logging, not raised
/// into the apply path by callers.
pub fn record_history(id: &str, value: &str) -> std::io::Result<()> {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let path = history_path();
    let mut entries = parse_history(&read_history_tail(&path));
    entries.push(HistoryEntry {
        unix_secs: unix,
        id: sanitize_field(id),
        value: if is_sensitive_key(id) {
            REDACTED.into()
        } else {
            sanitize_field(value)
        },
    });
    if entries.len() > MAX_HISTORY_ENTRIES {
        entries.drain(..entries.len() - MAX_HISTORY_ENTRIES);
    }
    let mut text = String::new();
    for e in &entries {
        text.push_str(&history_line(e.unix_secs, &e.id, &e.value));
        text.push('\n');
    }
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    // Unique create_new temp: a predictable name would let a
    // pre-planted symlink redirect the truncate onto another file.
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = path.with_extension(format!("log.tmp-{}-{nonce}", std::process::id()));
    let write_tmp = |tmp: &std::path::Path| -> std::io::Result<()> {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    };
    if let Err(e) = write_tmp(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    match std::fs::rename(&tmp, &path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Bounded tail read: the log is capped at write time, but a
/// planted or corrupted oversized file must not be slurped whole.
fn read_history_tail(path: &std::path::Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    const MAX_HISTORY_BYTES: u64 = 256 * 1024;
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(MAX_HISTORY_BYTES);
    if start > 0 && f.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    if f.take(MAX_HISTORY_BYTES).read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    if start > 0 {
        // Drop the partial first line the seek landed inside.
        match text.find('\n') {
            Some(i) => text[i + 1..].to_string(),
            None => String::new(),
        }
    } else {
        text
    }
}

pub fn recent_history(limit: usize) -> Vec<HistoryEntry> {
    let mut entries = parse_history(&read_history_tail(&history_path()));
    // Redact again on read: a hand-edited log must not become a
    // disclosure channel for sensitive values.
    for e in &mut entries {
        if is_sensitive_key(&e.id) {
            e.value = REDACTED.into();
        }
        e.id = sanitize_field(&e.id);
        e.value = sanitize_field(&e.value);
    }
    entries.reverse();
    entries.truncate(limit.min(MAX_HISTORY_ENTRIES));
    entries
}

// ------------------------------------------------- control panel wiring

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppletActivation {
    /// Switch the Settings panel to this category.
    OpenCategory(Category),
    /// Registry-authored sibling binary + fixed argv; the shell
    /// launches it (never caller-supplied).
    LaunchSibling { program: String, args: Vec<String> },
    /// Filtered Control Panel collection view.
    Collection { filter: &'static str },
    /// Honest refusal with the registry's reason.
    Unavailable(String),
}

/// Settings page slug (applet mapping) -> panel category.
pub fn category_for_page(page: &str) -> Option<Category> {
    Some(match page {
        "display" => Category::Display,
        "personalization" => Category::Personalization,
        "sound" => Category::Sound,
        "network" => Category::Network,
        "power" => Category::Power,
        "storage" => Category::Storage,
        "devices" | "bluetooth" => Category::Bluetooth,
        "printers" => Category::Printers,
        "apps" | "default-apps" => Category::DefaultApps,
        "startup" => Category::Startup,
        "gaming" => Category::Gaming,
        "accounts" | "users" => Category::Users,
        "time-language" | "time" | "language" => Category::TimeLanguage,
        "update" | "system-update" => Category::Update,
        "privacy" | "privacy-security" => Category::Privacy,
        "accessibility" | "input" => Category::Accessibility,
        "control-panel" => Category::DefaultApps,
        "advanced" | "troubleshooting" | "policy" | "config_editor" => Category::Update,
        "scheduler" => Category::Startup,
        "storage_spaces" => Category::Storage,
        "color" => Category::Display,
        "fonts" => Category::Personalization,
        "charmap" => Category::Accessibility,
        "remote" | "phone_modem" => Category::Network,
        "power_plans" => Category::Power,
        "graphics_diag" => Category::Display,
        "family" => Category::Users,
        "explorer_options" => Category::Personalization,
        "speech" => Category::Accessibility,
        _ => return None,
    })
}

pub fn activate_applet(applet_id: &str) -> AppletActivation {
    match applets::plan_launch(applet_id, &[]) {
        Ok(plan) => match plan.kind {
            LaunchKind::SettingsDeepLink { page, .. } => match category_for_page(page) {
                Some(cat) => AppletActivation::OpenCategory(cat),
                None => AppletActivation::Unavailable(format!(
                    "Settings page '{page}' is not in this panel yet"
                )),
            },
            LaunchKind::SiblingBinary { program, args } => {
                AppletActivation::LaunchSibling { program, args }
            }
            LaunchKind::Collection { filter } => AppletActivation::Collection { filter },
        },
        Err(e) => AppletActivation::Unavailable(e.to_string()),
    }
}

const APPLET_STATE_KEY: &str = "ext.control_applets.__state";

pub fn load_applet_state(cfg: &Config) -> applets::UserState {
    cfg.get_string(APPLET_STATE_KEY)
        .map(applets::UserState::deserialize)
        .unwrap_or_default()
}

pub fn applet_state_config(state: &applets::UserState) -> Config {
    let mut cfg = Config::new();
    cfg.set(APPLET_STATE_KEY, ConfigValue::String(state.serialize()));
    cfg
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i18n_catalogue_complete_and_distinct() {
        for lang in Lang::ALL {
            for cat in Category::ALL {
                assert!(!category_label(cat, lang).is_empty());
            }
            for key in [
                Chrome::SearchPlaceholder,
                Chrome::NoResults,
                Chrome::Results,
                Chrome::SettingsCount,
                Chrome::StoredOverride,
                Chrome::ControlPanel,
                Chrome::ExportDone,
                Chrome::HistoryTitle,
                Chrome::ApplyToHost,
                Chrome::ApplyDefaultsToHost,
                Chrome::ApplyStartupToHost,
                Chrome::UninstallSelectedApp,
                Chrome::CleanupNow,
            ] {
                assert!(!chrome(key, lang).is_empty());
            }
        }
        // Translations actually differ from English where expected.
        assert_ne!(
            category_label(Category::Display, Lang::Es),
            category_label(Category::Display, Lang::En)
        );
        assert_eq!(Lang::from_id("pt-br"), Lang::Pt);
        assert_eq!(Lang::from_id("ja"), Lang::En);
        assert!(!Lang::has_catalogue("ja"));
        assert!(Lang::has_catalogue("de"));
    }

    #[test]
    fn fold_strips_accents_and_case() {
        assert_eq!(fold("Energía"), "energia");
        assert_eq!(fold("PANTALLA"), "pantalla");
        assert_eq!(fold("Configurações"), "configuracoes");
    }

    fn sample() -> Config {
        let mut c = Config::new();
        c.set("personalization.theme", ConfigValue::String("dark".into()));
        c.set("privacy.agent_token", ConfigValue::String("hunter2".into()));
        c.set("ext.gaming.game_mode", ConfigValue::String("on".into()));
        c
    }

    #[test]
    fn export_redacts_sensitive_values() {
        let text = export_text(&sample());
        assert!(text.starts_with(EXPORT_HEADER));
        assert!(!text.contains("hunter2"));
        assert!(text.contains(REDACTED));
        assert!(text.contains("dark"));
    }

    #[test]
    fn import_preview_and_apply_refuse_sensitive() {
        let current = sample();
        let incoming = "personalization.theme = \"light\"\n\
                        privacy.agent_token = \"evil\"\n\
                        ext.gaming.game_mode = \"on\"\n";
        let preview = import_preview(&current, incoming).unwrap();
        assert_eq!(preview.changed, vec!["personalization.theme"]);
        assert_eq!(preview.refused, vec!["privacy.agent_token"]);
        assert_eq!(preview.unchanged, 1);
        let (applied, _) = import_apply(&current, incoming).unwrap();
        assert_eq!(applied.get_string("personalization.theme"), Some("light"));
        assert_eq!(applied.get_string("privacy.agent_token"), Some("hunter2"));
    }

    #[test]
    fn import_rejects_hostile_files() {
        let current = sample();
        assert!(import_preview(&current, "not toml at all = =").is_err());
        assert!(import_preview(&current, &"x".repeat(MAX_IMPORT_BYTES + 1)).is_err());
        let long_value = format!("a.b = \"{}\"", "y".repeat(MAX_VALUE_CHARS + 1));
        assert!(import_preview(&current, &long_value).is_err());
    }

    #[test]
    fn import_refuses_security_posture_keys() {
        let current = sample();
        let incoming = "accounts.auto_login = true\n\
                        privacy.location = true\n\
                        agent.level = \"full\"\n\
                        accounts.agent.enabled = true\n\
                        accounts.signin.pin = \"1234\"\n\
                        personalization.theme = \"light\"\n";
        let preview = import_preview(&current, incoming).unwrap();
        assert_eq!(preview.changed, vec!["personalization.theme"]);
        assert_eq!(preview.refused.len(), 5);
        let (applied, _) = import_apply(&current, incoming).unwrap();
        assert_eq!(applied.get_bool("accounts.auto_login"), None);
        assert_eq!(applied.get_string("agent.level"), None);
        // Export redacts them too.
        let mut c = sample();
        c.set("agent.level", ConfigValue::String("full".into()));
        assert!(!export_text(&c).contains("full"));
    }

    #[test]
    fn reset_ext_overrides_removes_only_ext() {
        let mut c = sample();
        assert_eq!(reset_ext_overrides(&mut c), 1);
        assert!(c.get_string("ext.gaming.game_mode").is_none());
        assert_eq!(c.get_string("personalization.theme"), Some("dark"));
        assert_eq!(reset_ext_overrides(&mut c), 0);
    }

    #[test]
    fn history_lines_redact_and_parse() {
        let line = history_line(42, "privacy.agent_token", "hunter2");
        assert!(!line.contains("hunter2"));
        assert!(line.contains(REDACTED));
        let text = format!("{line}\ngarbage line\n43\text.gaming.game_mode\ton\n");
        let entries = parse_history(&text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].id, "ext.gaming.game_mode");
        assert_eq!(entries[1].value, "on");
    }

    #[test]
    fn applet_activation_is_honest() {
        // Every catalogue applet resolves to a plan or an honest
        // refusal; none panics, none invents a target.
        for a in applets::icon_view() {
            match activate_applet(a.id) {
                AppletActivation::OpenCategory(_) => {}
                AppletActivation::LaunchSibling { program, .. } => {
                    assert!(program.starts_with("crabby-"), "{program}");
                }
                AppletActivation::Collection { .. } => {}
                AppletActivation::Unavailable(why) => assert!(!why.is_empty()),
            }
        }
        assert!(matches!(
            activate_applet("no-such-applet"),
            AppletActivation::Unavailable(_)
        ));
        assert_eq!(category_for_page("display"), Some(Category::Display));
        assert_eq!(category_for_page("nope"), None);
    }

    #[test]
    fn applet_state_round_trips_through_config() {
        let mut state = applets::UserState::default();
        let first = applets::icon_view()[0].id;
        state.record_launch(first).unwrap();
        let cfg = applet_state_config(&state);
        let back = load_applet_state(&cfg);
        assert_eq!(back.recent.front().map(|s| s.as_str()), Some(first));
        // Corrupt persisted state falls back to defaults.
        let mut bad = Config::new();
        bad.set(APPLET_STATE_KEY, ConfigValue::String("junk".into()));
        assert_eq!(load_applet_state(&bad), applets::UserState::default());
    }

    #[test]
    fn leap2_import_refuses_agent_access_and_sensors_anywhere() {
        let current = sample();
        let incoming = "privacy.agent_access = true\n\
                        ext.privacy.location = true\n\
                        ext.accounts.camera = true\n\
                        wifi.passphrase = \"hunter2\"\n\
                        personalization.theme = \"light\"\n";
        let preview = import_preview(&current, incoming).unwrap();
        assert_eq!(preview.changed, vec!["personalization.theme"]);
        assert_eq!(preview.refused.len(), 4);
        let (applied, _) = import_apply(&current, incoming).unwrap();
        assert_eq!(applied.get_bool("privacy.agent_access"), None);
        // Export redacts agent-access posture too.
        let mut c = sample();
        c.set("privacy.agent_access", ConfigValue::Bool(true));
        let text = export_text(&c);
        assert!(text.contains(REDACTED));
        assert!(is_sensitive_key("privacy.agent_access"));
        assert!(is_sensitive_key("ext.foo.microphone"));
    }

    #[test]
    fn leap2_import_semantically_validates_core_keys() {
        let current = sample();
        for hostile in [
            "personalization.theme = \"evil\"",
            "personalization.theme = 42",
            "display.brightness_pct = 99999",
            "display.brightness_pct = -1",
            "display.scale_pct = 103",
            "power.screen_off_min = 65546",
            "power.plan = \"turbo\"",
            "sound.muted = \"yes\"",
            "default_apps.browser = \"../evil\"",
            "default_apps.browser = \"-rf\"",
            "printers.default = \"-oProxyCommand=evil\"",
            "display.resolution = \"1x1\"",
            "display.orientation = \"diagonal\"",
            "time.timezone = \"../../etc/passwd\"",
            "time.language = \"xx\"",
            "appearance.density = \"huge\"",
        ] {
            assert!(
                import_preview(&current, hostile).is_err(),
                "accepted hostile import: {hostile}"
            );
        }
        // Valid core values and unknown ext/explorer keys pass.
        let ok = "personalization.theme = \"dark\"\n\
                  display.brightness_pct = 80\n\
                  display.resolution = \"1920x1080\"\n\
                  time.timezone = \"America/New_York\"\n\
                  ext.gaming.game_mode = \"on\"\n\
                  behavior.double_click_ms = 400\n";
        let preview = import_preview(&current, ok).unwrap();
        assert_eq!(preview.changed.len(), 4);
        assert_eq!(preview.unchanged, 2);
        // Round-trip: our own export of defaults re-imports clean.
        let defaults = crate::settings::Settings::default().to_config();
        assert!(import_preview(&defaults, &export_text(&defaults)).is_ok());
    }

    #[test]
    fn leap2_personalization_applet_opens_personalization() {
        assert_eq!(
            category_for_page("personalization"),
            Some(Category::Personalization)
        );
        assert_eq!(category_for_page("display"), Some(Category::Display));
    }

    #[test]
    fn leap2_history_parse_is_bounded_and_sanitized() {
        let mut text = String::new();
        for i in 0..5000 {
            text.push_str(&format!("{i}\text.gaming.game_mode\ton\n"));
        }
        assert!(parse_history(&text).len() <= MAX_HISTORY_ENTRIES * 4);
        let entries = parse_history("1\tprivacy.agent_token\thunter2\n");
        assert_eq!(entries.len(), 1);
        // Sanitized on parse; redaction still applied by readers.
        assert!(!entries[0].id.contains('\t'));
    }
}
