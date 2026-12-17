//! Chrome i18n (En/Fr/De/Es). Labels only; filenames, EXIF and
//! profile names are never translated.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    En,
    Fr,
    De,
    Es,
}

impl Locale {
    pub fn parse(s: &str) -> Option<Self> {
        match s
            .trim()
            .to_ascii_lowercase()
            .split(['-', '_', '.'])
            .next()
            .unwrap_or("")
        {
            "en" => Some(Self::En),
            "fr" => Some(Self::Fr),
            "de" => Some(Self::De),
            "es" => Some(Self::Es),
            _ => None,
        }
    }
    pub fn from_env() -> Self {
        for key in ["CRABBY_VIEWER_LOCALE", "CRABBY_LOCALE", "LC_ALL", "LANG"] {
            if let Ok(v) = std::env::var(key) {
                if let Some(l) = Self::parse(&v) {
                    return l;
                }
            }
        }
        Self::En
    }
}

pub struct Strings {
    pub gallery: &'static str,
    pub albums: &'static str,
    pub edit: &'static str,
    pub fit: &'static str,
    pub rotate: &'static str,
    pub info: &'static str,
    pub play: &'static str,
    pub pause: &'static str,
    pub resume: &'static str,
    pub theme: &'static str,
    pub recent: &'static str,
    pub open_demo: &'static str,
}

pub fn strings(locale: Locale) -> Strings {
    match locale {
        Locale::En => Strings {
            gallery: "Gallery",
            albums: "Albums",
            edit: "Edit",
            fit: "Fit",
            rotate: "Rotate",
            info: "Info",
            play: "Play",
            pause: "Pause",
            resume: "Resume",
            theme: "Theme",
            recent: "Recent photos",
            open_demo: "Open demo gallery",
        },
        Locale::Fr => Strings {
            gallery: "Galerie",
            albums: "Albums",
            edit: "Modifier",
            fit: "Ajuster",
            rotate: "Pivoter",
            info: "Infos",
            play: "Lire",
            pause: "Pause",
            resume: "Reprendre",
            theme: "Thème",
            recent: "Photos récentes",
            open_demo: "Ouvrir la galerie démo",
        },
        Locale::De => Strings {
            gallery: "Galerie",
            albums: "Alben",
            edit: "Bearbeiten",
            fit: "Anpassen",
            rotate: "Drehen",
            info: "Info",
            play: "Abspielen",
            pause: "Pause",
            resume: "Weiter",
            theme: "Design",
            recent: "Zuletzt angesehen",
            open_demo: "Demo-Galerie öffnen",
        },
        Locale::Es => Strings {
            gallery: "Galería",
            albums: "Álbumes",
            edit: "Editar",
            fit: "Ajustar",
            rotate: "Girar",
            info: "Info",
            play: "Reproducir",
            pause: "Pausar",
            resume: "Continuar",
            theme: "Tema",
            recent: "Fotos recientes",
            open_demo: "Abrir galería demo",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_parse_and_catalog_complete() {
        assert_eq!(Locale::parse("fr_FR.UTF-8"), Some(Locale::Fr));
        assert_eq!(Locale::parse("de-DE"), Some(Locale::De));
        assert_eq!(Locale::parse("xx"), None);
        for l in [Locale::En, Locale::Fr, Locale::De, Locale::Es] {
            let s = strings(l);
            for v in [
                s.gallery,
                s.albums,
                s.edit,
                s.fit,
                s.rotate,
                s.info,
                s.play,
                s.pause,
                s.resume,
                s.theme,
                s.recent,
                s.open_demo,
            ] {
                assert!(!v.is_empty());
            }
        }
        assert_eq!(strings(Locale::Fr).gallery, "Galerie");
    }
}
