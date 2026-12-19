//! Settings deep links: `crabby-settings://<page>` (optionally
//! `crabby-settings://<page>/<row-id>` to focus one row).
//!
//! This is the contract Crabby Search's settings catalog emits
//! (its `settings:<slug>` items carry the link in preview
//! metadata) and the shell resolves on launch
//! (`--open-settings=<link>` / `--settings-page=<slug>`).
//! Resolution is pure and total: unknown pages, hostile
//! characters, over-long input and extra path segments are
//! rejected with a reason, never guessed. Aliases cover the
//! search catalog slugs (`appearance`, `accounts`, `keyboard`,
//! `search`, `about`, `wallpaper`, `notifications`) beside the
//! sixteen real settings categories, so every catalog entry
//! lands on a real page. A row id is carried through for the
//! settings UI to focus; it is validated as an identifier and
//! never executed or used as a path.

use crate::settings::Category;

/// Longest accepted link; anything longer is not a deep link.
pub const MAX_DEEPLINK_CHARS: usize = 256;
/// Longest accepted row id.
pub const MAX_ROW_ID_CHARS: usize = 96;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsDeepLink {
    pub category: Category,
    /// Canonical slug (round-trips through [`Self::to_uri`]).
    pub slug: &'static str,
    /// Optional settings row to focus on open.
    pub row: Option<String>,
}

/// Canonical slug per category (stable public contract).
pub fn category_slug(category: Category) -> &'static str {
    match category {
        Category::Display => "display",
        Category::Sound => "sound",
        Category::Network => "network",
        Category::Power => "power",
        Category::Storage => "storage",
        Category::Bluetooth => "bluetooth",
        Category::Printers => "printers",
        Category::DefaultApps => "default-apps",
        Category::Startup => "startup",
        Category::Personalization => "personalization",
        Category::Gaming => "gaming",
        Category::Users => "users",
        Category::TimeLanguage => "time-language",
        Category::Update => "update",
        Category::Privacy => "privacy",
        Category::Accessibility => "accessibility",
    }
}

/// Every accepted page slug/alias and where it lands. Search
/// catalog slugs are included so no catalog entry is a dead end.
const PAGE_ALIASES: &[(&str, Category)] = &[
    ("display", Category::Display),
    ("sound", Category::Sound),
    ("audio", Category::Sound),
    ("network", Category::Network),
    ("wifi", Category::Network),
    ("wi-fi", Category::Network),
    ("power", Category::Power),
    ("battery", Category::Power),
    ("storage", Category::Storage),
    ("disk", Category::Storage),
    ("bluetooth", Category::Bluetooth),
    ("devices", Category::Bluetooth),
    ("printers", Category::Printers),
    ("printer", Category::Printers),
    ("default-apps", Category::DefaultApps),
    ("apps", Category::DefaultApps),
    ("startup", Category::Startup),
    ("autostart", Category::Startup),
    ("personalization", Category::Personalization),
    ("appearance", Category::Personalization),
    ("wallpaper", Category::Personalization),
    ("theme", Category::Personalization),
    ("gaming", Category::Gaming),
    ("users", Category::Users),
    ("accounts", Category::Users),
    ("account", Category::Users),
    ("time-language", Category::TimeLanguage),
    ("time", Category::TimeLanguage),
    ("language", Category::TimeLanguage),
    ("keyboard", Category::TimeLanguage),
    ("update", Category::Update),
    ("updates", Category::Update),
    ("privacy", Category::Privacy),
    ("security", Category::Privacy),
    ("accessibility", Category::Accessibility),
    // Catalog pages without a dedicated category land on the
    // closest real page rather than nowhere.
    ("notifications", Category::Privacy),
    ("search", Category::Privacy),
    ("about", Category::Update),
];

/// Resolve a bare page slug/alias (search catalog form).
pub fn category_for_slug(slug: &str) -> Option<Category> {
    let key = slug.trim().to_ascii_lowercase();
    PAGE_ALIASES
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, cat)| *cat)
        .or_else(|| Category::from_name(&key))
}

fn valid_row_id(row: &str) -> bool {
    !row.is_empty()
        && row.chars().count() <= MAX_ROW_ID_CHARS
        && row
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !row.starts_with('.')
        && !row.ends_with('.')
        && !row.contains("..")
}

impl SettingsDeepLink {
    pub fn to_uri(&self) -> String {
        match &self.row {
            Some(row) => format!("crabby-settings://{}/{row}", self.slug),
            None => format!("crabby-settings://{}", self.slug),
        }
    }
}

/// Parse `crabby-settings://<page>[/<row>]`, a bare page slug,
/// or the search item id form `settings:<slug>`.
pub fn parse_settings_deeplink(raw: &str) -> Result<SettingsDeepLink, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("empty settings link".into());
    }
    if text.chars().count() > MAX_DEEPLINK_CHARS {
        return Err(format!(
            "settings link longer than {MAX_DEEPLINK_CHARS} chars"
        ));
    }
    if text.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("settings link contains whitespace or control characters".into());
    }
    // Scheme is case-insensitive (URI rule) and both spellings
    // in circulation resolve: `crabby-settings://` (search
    // catalog / CLI) and `settings://` (the registry's
    // `deep_link` form the shell status line and agent verbs
    // emit), plus the bare `settings:<slug>` item id. Without
    // this a link the shell itself printed was rejected by
    // `--open-settings`.
    let lower = text.to_ascii_lowercase();
    let rest = ["crabby-settings://", "settings://", "settings:"]
        .iter()
        .find(|scheme| lower.starts_with(**scheme))
        .map(|scheme| &text[scheme.len()..])
        .unwrap_or(text);
    if rest.contains(['?', '#', '\\', '@']) {
        return Err("settings link must be crabby-settings://<page>[/<row>]".into());
    }
    let mut parts = rest.split('/');
    let page = parts.next().unwrap_or("");
    let row = parts.next();
    if parts.next().is_some() {
        return Err("settings link has too many path segments".into());
    }
    if page.is_empty() {
        return Err("settings link names no page".into());
    }
    let category =
        category_for_slug(page).ok_or_else(|| format!("unknown settings page '{page}'"))?;
    let row = match row {
        None => None,
        Some(r) if valid_row_id(r) => Some(r.to_string()),
        Some(_) => return Err("invalid settings row id in link".into()),
    };
    Ok(SettingsDeepLink {
        category,
        slug: category_slug(category),
        row,
    })
}

/// All canonical links, for help text and catalog checks.
pub fn all_deeplinks() -> Vec<String> {
    Category::ALL
        .iter()
        .map(|c| format!("crabby-settings://{}", category_slug(*c)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_links_round_trip() {
        assert_eq!(all_deeplinks().len(), 16);
        for cat in Category::ALL {
            let link =
                parse_settings_deeplink(&format!("crabby-settings://{}", category_slug(cat)))
                    .unwrap();
            assert_eq!(link.category, cat);
            assert_eq!(
                link.to_uri(),
                format!("crabby-settings://{}", category_slug(cat))
            );
        }
    }

    #[test]
    fn search_catalog_slugs_all_resolve() {
        // Every slug Crabby Search's settings catalog emits.
        for slug in [
            "appearance",
            "wallpaper",
            "display",
            "network",
            "bluetooth",
            "sound",
            "notifications",
            "privacy",
            "accounts",
            "accessibility",
            "keyboard",
            "search",
            "about",
            "power",
            "storage",
            "printers",
            "default-apps",
            "startup",
            "gaming",
            "time-language",
            "update",
        ] {
            let link = parse_settings_deeplink(&format!("settings:{slug}"))
                .unwrap_or_else(|e| panic!("{slug}: {e}"));
            assert!(link.to_uri().starts_with("crabby-settings://"));
        }
        assert_eq!(
            parse_settings_deeplink("crabby-settings://appearance")
                .unwrap()
                .category,
            Category::Personalization
        );
        assert_eq!(
            parse_settings_deeplink("wifi").unwrap().category,
            Category::Network
        );
    }

    #[test]
    fn row_focus_and_hostile_input() {
        let link = parse_settings_deeplink("crabby-settings://display/night-light").unwrap();
        assert_eq!(link.row.as_deref(), Some("night-light"));
        assert_eq!(link.to_uri(), "crabby-settings://display/night-light");
        for bad in [
            "",
            "crabby-settings://",
            "crabby-settings://nope",
            "crabby-settings://display/a/b",
            "crabby-settings://display/../etc",
            "crabby-settings://display?x=1",
            "crabby-settings://display#frag",
            "crabby-settings://dis play",
            "https://example.com/display",
        ] {
            assert!(parse_settings_deeplink(bad).is_err(), "{bad:?} must fail");
        }
        assert!(parse_settings_deeplink(&"x".repeat(300)).is_err());
    }

    #[test]
    fn registry_and_uppercase_schemes_resolve() {
        // The registry's deep_link form and URI case-insensitive
        // schemes must land on the same page as the canonical
        // crabby-settings:// form.
        for link in [
            "settings://display/display.brightness",
            "SETTINGS://Display/display.brightness",
            "Crabby-Settings://display/display.brightness",
            "settings:display",
        ] {
            let parsed = parse_settings_deeplink(link).unwrap_or_else(|e| panic!("{link}: {e}"));
            assert_eq!(parsed.category, Category::Display, "{link}");
        }
        assert_eq!(
            parse_settings_deeplink("settings://display/display.brightness")
                .unwrap()
                .row
                .as_deref(),
            Some("display.brightness")
        );
        for bad in [
            "settings://display/.hidden",
            "settings://display/trail.",
            "settings://display/a..b",
            "settings://display/%2e%2e",
            "crabby-settings://display\\brightness",
            "crabby-settings://display@evil",
        ] {
            assert!(parse_settings_deeplink(bad).is_err(), "{bad:?} must fail");
        }
    }
}
