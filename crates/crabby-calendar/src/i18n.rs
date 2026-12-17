//! Locale names for the calendar surface: month and weekday
//! names, view labels, and the two toolbar actions, in English,
//! Spanish, French and German. Unknown locales fall back to
//! English (never a half-translated mix for these names).
//! Selected by `CRABBY_LOCALE`, else `LANG`, else English.
//! Event content, ICS and the store stay locale-independent.

use crate::datetime::Weekday;
use crate::views::ViewKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocaleNames {
    pub tag: &'static str,
    pub months: [&'static str; 12],
    pub months_short: [&'static str; 12],
    /// Monday-first.
    pub weekdays_short: [&'static str; 7],
    pub weekdays_long: [&'static str; 7],
    pub today: &'static str,
    pub new_event: &'static str,
    pub calendars: &'static str,
    pub search: &'static str,
}

const EN: LocaleNames = LocaleNames {
    tag: "en",
    months: [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ],
    months_short: [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ],
    weekdays_short: ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
    weekdays_long: [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ],
    today: "Today",
    new_event: "New event",
    calendars: "Calendars",
    search: "Search events",
};

const ES: LocaleNames = LocaleNames {
    tag: "es",
    months: [
        "enero",
        "febrero",
        "marzo",
        "abril",
        "mayo",
        "junio",
        "julio",
        "agosto",
        "septiembre",
        "octubre",
        "noviembre",
        "diciembre",
    ],
    months_short: [
        "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
    ],
    weekdays_short: ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"],
    weekdays_long: [
        "lunes",
        "martes",
        "miércoles",
        "jueves",
        "viernes",
        "sábado",
        "domingo",
    ],
    today: "Hoy",
    new_event: "Nuevo evento",
    calendars: "Calendarios",
    search: "Buscar eventos",
};

const FR: LocaleNames = LocaleNames {
    tag: "fr",
    months: [
        "janvier",
        "février",
        "mars",
        "avril",
        "mai",
        "juin",
        "juillet",
        "août",
        "septembre",
        "octobre",
        "novembre",
        "décembre",
    ],
    months_short: [
        "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
        "déc.",
    ],
    weekdays_short: ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."],
    weekdays_long: [
        "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche",
    ],
    today: "Aujourd'hui",
    new_event: "Nouvel événement",
    calendars: "Calendriers",
    search: "Rechercher",
};

const DE: LocaleNames = LocaleNames {
    tag: "de",
    months: [
        "Januar",
        "Februar",
        "März",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
    ],
    months_short: [
        "Jan", "Feb", "Mär", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dez",
    ],
    weekdays_short: ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"],
    weekdays_long: [
        "Montag",
        "Dienstag",
        "Mittwoch",
        "Donnerstag",
        "Freitag",
        "Samstag",
        "Sonntag",
    ],
    today: "Heute",
    new_event: "Neuer Termin",
    calendars: "Kalender",
    search: "Termine suchen",
};

impl LocaleNames {
    /// Resolve a BCP-47/POSIX tag (`es-ES`, `de_DE.UTF-8`) by
    /// language; unknown languages fall back to English.
    pub fn for_tag(tag: &str) -> LocaleNames {
        let lang = tag
            .split(['-', '_', '.'])
            .next()
            .unwrap_or("en")
            .to_ascii_lowercase();
        match lang.as_str() {
            "es" => ES,
            "fr" => FR,
            "de" => DE,
            _ => EN,
        }
    }

    pub fn from_env() -> LocaleNames {
        let tag = std::env::var("CRABBY_LOCALE")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| std::env::var("LANG").ok())
            .unwrap_or_else(|| "en".into());
        Self::for_tag(&tag)
    }

    pub fn month_name(self, month: u32) -> &'static str {
        self.months[((month.max(1).min(12)) - 1) as usize]
    }

    pub fn weekday_short(self, day: Weekday) -> &'static str {
        self.weekdays_short[day.index() as usize]
    }

    pub fn weekday_long(self, day: Weekday) -> &'static str {
        self.weekdays_long[day.index() as usize]
    }

    pub fn view_label(self, view: ViewKind) -> &'static str {
        match (self.tag, view) {
            ("es", ViewKind::Month) => "Mes",
            ("es", ViewKind::Week) => "Semana",
            ("es", ViewKind::Day) => "Día",
            ("es", ViewKind::Agenda) => "Agenda",
            ("es", ViewKind::Year) => "Año",
            ("fr", ViewKind::Month) => "Mois",
            ("fr", ViewKind::Week) => "Semaine",
            ("fr", ViewKind::Day) => "Jour",
            ("fr", ViewKind::Agenda) => "Agenda",
            ("fr", ViewKind::Year) => "Année",
            ("de", ViewKind::Month) => "Monat",
            ("de", ViewKind::Week) => "Woche",
            ("de", ViewKind::Day) => "Tag",
            ("de", ViewKind::Agenda) => "Agenda",
            ("de", ViewKind::Year) => "Jahr",
            (_, v) => v.label(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_resolve_by_language_with_english_fallback() {
        assert_eq!(LocaleNames::for_tag("es-ES").month_name(12), "diciembre");
        assert_eq!(
            LocaleNames::for_tag("de_DE.UTF-8").weekday_long(Weekday::Mon),
            "Montag"
        );
        assert_eq!(
            LocaleNames::for_tag("fr").view_label(ViewKind::Year),
            "Année"
        );
        assert_eq!(LocaleNames::for_tag("pt-BR").tag, "en");
        assert_eq!(LocaleNames::for_tag("").tag, "en");
    }
}
