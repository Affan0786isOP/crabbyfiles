//! Font picker model for the Text tool: the family catalog,
//! selection/search/scroll state, and honest resolution of a
//! chosen family to a rasterizable [`Font`].
//!
//! The catalog is the suite text engine's existing
//! [`FontDatabase`] (system font directories, every face of a
//! `.ttc` collection registered separately), grouped by family
//! name. Grouping is presentation only: each family keeps the
//! path + face index of one representative face (the most
//! regular-looking one — filename heuristics, Latin coverage
//! preferred), and that exact face is what preview and commit
//! rasterize with. There is no weight/style axis picker yet:
//! bold stays the suite's synthetic bold, labelled as such.
//!
//! Honest limits:
//! - Colour-bitmap-only families (e.g. colour emoji) are
//!   omitted and counted: the text engine resolves and
//!   measures them but rasterizes empty until CBDT decoding
//!   exists, so listing them would promise pixels we cannot
//!   produce.
//! - A family without Latin coverage is listed (it may be the
//!   right face for its script) but flagged `covers_latin =
//!   false`; its preview sample then shows `.notdef` boxes for
//!   Latin letters, which is exactly what committing Latin
//!   text in it would paint. Nothing is faked with the UI font.
//! - Scanning the system directories probes every font file
//!   (seconds on a machine with thousands of faces), so the
//!   GUI builds the catalog lazily on first open and caches
//!   it for the session.
//! - The chosen family name persists across restarts in
//!   Paint's settings file (GUI-owned; this module only
//!   resolves names). A restored name that is no longer
//!   installed falls back honestly via `resolve`.

use std::path::PathBuf;

use crabby_text::{embedded_fallback_font, load_ui_font, Font, FontDatabase};

/// One selectable family in the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFamily {
    /// Family name as the face reports it (name table ID 1/16).
    pub name: String,
    /// Non-colour-bitmap faces found in this family.
    pub face_count: usize,
    /// Representative face covers `A`, `a` and `0`.
    pub covers_latin: bool,
    /// The embedded fallback face (always present, so the
    /// catalog is never empty even with no system fonts).
    pub embedded: bool,
    /// Representative face file; `None` for the embedded face.
    pub path: Option<PathBuf>,
    /// Face index within a `.ttc` collection (0 for plain).
    pub face_index: usize,
    /// Index into the catalog database's faces, for borrowed
    /// preview rendering; `None` for the embedded face.
    pub db_face: Option<usize>,
}

/// The grouped family catalog plus the database it came from
/// (kept so preview rows can borrow loaded faces).
pub struct FontCatalog {
    db: FontDatabase,
    families: Vec<FontFamily>,
    /// Families dropped because every face is colour-bitmap.
    pub omitted_color_families: usize,
    /// Faces probed in total (before grouping/omission).
    pub face_total: usize,
}

fn coverage_has(coverage: &[(u32, u32)], cp: u32) -> bool {
    coverage
        .binary_search_by(|&(s, e)| {
            if cp < s {
                std::cmp::Ordering::Greater
            } else if cp > e {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// How regular-looking a face is, from its filename: the
/// representative of a family should be its plain roman face,
/// not Bold Italic Light Condensed. Higher is plainer.
fn representative_score(path: &std::path::Path, covers_latin: bool) -> i32 {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>();
    let mut score = match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "ttf" => 6,
        "otf" => 4,
        _ => 2,
    };
    if covers_latin {
        score += 40;
    }
    for good in ["regular", "book", "roman"] {
        if stem.contains(good) {
            score += 30;
            break;
        }
    }
    for (bad, penalty) in [
        ("italic", 45),
        ("oblique", 45),
        ("bold", 40),
        ("black", 40),
        ("heavy", 40),
        ("semibold", 35),
        ("demibold", 35),
        ("extrabold", 45),
        ("thin", 35),
        ("extralight", 35),
        ("ultralight", 35),
        ("light", 30),
        ("condensed", 30),
        ("narrow", 30),
        ("medium", 15),
    ] {
        if stem.contains(bad) {
            score -= penalty;
        }
    }
    score
}

impl FontCatalog {
    /// Catalog over the usual system font directories. This
    /// probes every font file found; call it lazily (first
    /// picker open) and cache the result.
    pub fn system() -> Self {
        Self::from_database(FontDatabase::system())
    }

    /// Group a probed database into families. The embedded
    /// fallback family is always present (unless a system
    /// family already carries its name), so the result is
    /// never empty.
    pub fn from_database(db: FontDatabase) -> Self {
        let face_total = db.face_count();
        // (lowercased name) -> index into `families` under build.
        let mut order: Vec<String> = Vec::new();
        let mut groups: Vec<(FontFamily, i32)> = Vec::new();
        let mut color_only: Vec<String> = Vec::new();
        for (i, face) in db.faces().iter().enumerate() {
            let Some(name) = face
                .family
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
            else {
                continue;
            };
            if face.is_color_bitmap {
                let key = name.to_lowercase();
                if !color_only.contains(&key) {
                    color_only.push(key);
                }
                continue;
            }
            let covers_latin = ['A', 'a', '0']
                .iter()
                .all(|c| coverage_has(&face.coverage, *c as u32));
            let score = representative_score(&face.path, covers_latin);
            let key = name.to_lowercase();
            match order.iter().position(|k| *k == key) {
                Some(g) => {
                    groups[g].0.face_count += 1;
                    if score > groups[g].1 {
                        let count = groups[g].0.face_count;
                        groups[g].0 = FontFamily {
                            name: name.to_string(),
                            face_count: count,
                            covers_latin,
                            embedded: false,
                            path: Some(face.path.clone()),
                            face_index: face.index,
                            db_face: Some(i),
                        };
                        groups[g].1 = score;
                    }
                }
                None => {
                    order.push(key);
                    groups.push((
                        FontFamily {
                            name: name.to_string(),
                            face_count: 1,
                            covers_latin,
                            embedded: false,
                            path: Some(face.path.clone()),
                            face_index: face.index,
                            db_face: Some(i),
                        },
                        score,
                    ));
                }
            }
        }
        let mut families: Vec<FontFamily> = groups.into_iter().map(|(f, _)| f).collect();
        let omitted_color_families = color_only
            .iter()
            .filter(|key| !families.iter().any(|f| f.name.to_lowercase() == **key))
            .count();
        // Embedded fallback: the guaranteed floor.
        if let Some(embedded) = embedded_fallback_font() {
            let name = embedded
                .family_name()
                .unwrap_or_else(|| "Crabby Fallback Sans".to_string());
            if !families.iter().any(|f| f.name.eq_ignore_ascii_case(&name)) {
                families.push(FontFamily {
                    name,
                    face_count: 1,
                    covers_latin: true,
                    embedded: true,
                    path: None,
                    face_index: 0,
                    db_face: None,
                });
            }
        }
        families.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        });
        Self {
            db,
            families,
            omitted_color_families,
            face_total,
        }
    }

    pub fn families(&self) -> &[FontFamily] {
        &self.families
    }

    pub fn is_empty(&self) -> bool {
        self.families.is_empty()
    }

    /// Exact family lookup, case-insensitive (the persistence
    /// key is the family name). No fuzzy matching: a name
    /// that is not installed is a fallback, not a guess.
    pub fn find(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        self.families
            .iter()
            .position(|f| f.name.eq_ignore_ascii_case(name))
    }

    /// The family the Text tool starts from: the suite UI
    /// font's family when it is in the catalog (so picking
    /// nothing changes nothing), else the first Latin-covering
    /// family, else the embedded fallback.
    pub fn default_family(&self) -> usize {
        if let Some(ui) = load_ui_font() {
            if let Some(name) = ui.family_name() {
                if let Some(i) = self.find(&name) {
                    return i;
                }
            }
        }
        self.families
            .iter()
            .position(|f| f.covers_latin && !f.embedded)
            .or_else(|| self.families.iter().position(|f| f.embedded))
            .unwrap_or(0)
    }

    /// Load the representative face of family `index` as an
    /// owned font (what commit rasterizes with). `None` when
    /// the file vanished or no longer parses.
    pub fn load_family(&self, index: usize) -> Option<Font> {
        let family = self.families.get(index)?;
        if family.embedded {
            return embedded_fallback_font();
        }
        let path = family.path.as_ref()?;
        let bytes = std::fs::read(path).ok()?;
        Font::load_face(bytes, family.face_index).ok()
    }

    /// Borrow the representative face for preview rendering,
    /// loading it into the database cache on first use. The
    /// embedded face has no database entry; callers keep one
    /// loaded copy for it.
    pub fn preview_face(&mut self, index: usize) -> Option<&Font> {
        let db_face = self.families.get(index)?.db_face?;
        self.db
            .face_mut(db_face)
            .and_then(|face| face.load())
            .map(|(font, _)| font)
    }

    /// Resolve a requested family name to a font that can
    /// actually rasterize. Missing/unloadable names fall back
    /// to the UI font, then the embedded face, and say so —
    /// the caller surfaces `fell_back` instead of silently
    /// painting in a different typeface than the label claims.
    pub fn resolve(&self, requested: Option<&str>) -> Option<ResolvedFont> {
        if let Some(name) = requested {
            if let Some(index) = self.find(name) {
                if let Some(font) = self.load_family(index) {
                    return Some(ResolvedFont {
                        font,
                        family: self.families[index].name.clone(),
                        fell_back: false,
                    });
                }
            }
            // Requested but unavailable: fall through, flagged.
            return self.fallback_font().map(|(font, family)| ResolvedFont {
                font,
                family,
                fell_back: true,
            });
        }
        self.fallback_font().map(|(font, family)| ResolvedFont {
            font,
            family,
            fell_back: false,
        })
    }

    fn fallback_font(&self) -> Option<(Font, String)> {
        if let Some(ui) = load_ui_font() {
            let family = ui
                .family_name()
                .unwrap_or_else(|| "System UI font".to_string());
            return Some((ui, family));
        }
        embedded_fallback_font().map(|font| {
            let family = font
                .family_name()
                .unwrap_or_else(|| "Crabby Fallback Sans".to_string());
            (font, family)
        })
    }
}

/// A family name resolved to a loadable font.
pub struct ResolvedFont {
    pub font: Font,
    /// Family actually loaded (differs from the request when
    /// `fell_back`).
    pub family: String,
    pub fell_back: bool,
}

/// Picker interaction state: search query, selected family
/// (index into the catalog), and the scroll offset in
/// filtered rows. Pure model — the GUI owns drawing/hits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontPicker {
    pub query: String,
    pub selected: usize,
    pub scroll: usize,
}

impl FontPicker {
    pub fn new(selected: usize) -> Self {
        Self {
            query: String::new(),
            selected,
            scroll: 0,
        }
    }

    /// Catalog indices matching the query (case-insensitive
    /// substring on the family name; empty query = all).
    pub fn visible(&self, families: &[FontFamily]) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        families
            .iter()
            .enumerate()
            .filter(|(_, f)| q.is_empty() || f.name.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect()
    }

    /// Set the query; selection jumps to the first match so
    /// Enter always has a target, and scroll resets.
    pub fn set_query(&mut self, families: &[FontFamily], query: String) {
        self.query = query;
        self.scroll = 0;
        if let Some(&first) = self.visible(families).first() {
            self.selected = first;
        }
    }

    /// Move the selection by `delta` filtered rows, clamped.
    pub fn move_selection(&mut self, families: &[FontFamily], delta: i32) {
        let visible = self.visible(families);
        if visible.is_empty() {
            return;
        }
        let pos = visible
            .iter()
            .position(|&i| i == self.selected)
            .unwrap_or(0) as i32;
        let next = (pos + delta).clamp(0, visible.len() as i32 - 1) as usize;
        self.selected = visible[next];
    }

    /// Select by exact family name. Returns false (selection
    /// unchanged) when the family is not in the catalog —
    /// the missing-family case the caller reports.
    pub fn select_name(&mut self, families: &[FontFamily], name: &str) -> bool {
        match families
            .iter()
            .position(|f| f.name.eq_ignore_ascii_case(name.trim()))
        {
            Some(i) => {
                self.selected = i;
                true
            }
            None => false,
        }
    }

    /// Clamp scroll so the selected row is inside a viewport
    /// of `rows` filtered rows. Returns the filtered indices.
    pub fn ensure_visible(&mut self, families: &[FontFamily], rows: usize) -> Vec<usize> {
        let visible = self.visible(families);
        let rows = rows.max(1);
        if let Some(pos) = visible.iter().position(|&i| i == self.selected) {
            if pos < self.scroll {
                self.scroll = pos;
            } else if pos >= self.scroll + rows {
                self.scroll = pos + 1 - rows;
            }
        }
        let max_scroll = visible.len().saturating_sub(rows);
        self.scroll = self.scroll.min(max_scroll);
        visible
    }

    /// Scroll by whole rows (mouse wheel / scroll buttons),
    /// without moving the selection.
    pub fn scroll_by(&mut self, families: &[FontFamily], delta: i32, rows: usize) {
        let visible = self.visible(families).len();
        let max_scroll = visible.saturating_sub(rows.max(1)) as i32;
        self.scroll = (self.scroll as i32 + delta).clamp(0, max_scroll) as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn family(name: &str) -> FontFamily {
        FontFamily {
            name: name.to_string(),
            face_count: 1,
            covers_latin: true,
            embedded: false,
            path: None,
            face_index: 0,
            db_face: None,
        }
    }

    fn sample_families() -> Vec<FontFamily> {
        [
            "DejaVu Sans",
            "DejaVu Serif",
            "Liberation Mono",
            "Liberation Sans",
            "Noto Sans",
            "Noto Serif",
        ]
        .iter()
        .map(|n| family(n))
        .collect()
    }

    #[test]
    fn empty_catalog_still_offers_embedded_fallback() {
        let catalog = FontCatalog::from_database(FontDatabase::new());
        assert_eq!(catalog.families().len(), 1);
        let only = &catalog.families()[0];
        assert!(only.embedded && only.covers_latin);
        let font = catalog.load_family(0).expect("embedded face loads");
        let bmp = font.rasterize(font.glyph_id('A'), 32.0);
        assert!(bmp.data.iter().any(|&a| a > 0), "embedded A rasterizes");
        assert_eq!(catalog.default_family(), 0);
        assert_eq!(catalog.find(&only.name.to_lowercase()), Some(0));
        assert_eq!(catalog.find("No Such Family"), None);
    }

    #[test]
    fn missing_family_resolves_to_fallback_and_says_so() {
        let catalog = FontCatalog::from_database(FontDatabase::new());
        let resolved = catalog
            .resolve(Some("Definitely Not Installed 12345"))
            .expect("fallback always resolves");
        assert!(resolved.fell_back);
        assert!(!resolved.family.is_empty());
        let bmp = resolved.font.rasterize(resolved.font.glyph_id('A'), 32.0);
        assert!(bmp.data.iter().any(|&a| a > 0));
        // The embedded family itself resolves without fallback.
        let embedded_name = catalog.families()[0].name.clone();
        let resolved = catalog.resolve(Some(&embedded_name)).unwrap();
        assert!(!resolved.fell_back);
        assert_eq!(resolved.family, embedded_name);
        // No request = the UI-font default, not a fallback.
        assert!(!catalog.resolve(None).unwrap().fell_back);
    }

    #[test]
    fn grouping_dedupes_faces_and_picks_regular_representative() {
        let mut db = FontDatabase::new();
        let mut added = 0;
        for path in [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Oblique.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
        ] {
            added += db.add_file(Path::new(path));
        }
        if added < 4 {
            return; // DejaVu not installed in this environment
        }
        let catalog = FontCatalog::from_database(db);
        let names: Vec<&str> = catalog.families().iter().map(|f| f.name.as_str()).collect();
        // Sorted, deduped, embedded floor present.
        let mut sorted = names.clone();
        sorted.sort_by_key(|n| n.to_lowercase());
        assert_eq!(names, sorted);
        let sans = &catalog.families()[catalog.find("dejavu sans").unwrap()];
        assert_eq!(sans.face_count, 3);
        assert!(sans.covers_latin);
        let rep = sans.path.as_ref().unwrap().to_string_lossy().to_string();
        assert!(
            rep.ends_with("DejaVuSans.ttf"),
            "regular face represents the family, got {rep}"
        );
        assert!(catalog.find("DejaVu Serif").is_some());
        assert!(catalog.families().iter().any(|f| f.embedded));
        // The representative really loads and rasterizes.
        let font = catalog
            .load_family(catalog.find("DejaVu Sans").unwrap())
            .expect("representative loads");
        assert_eq!(font.family_name().as_deref(), Some("DejaVu Sans"));
        assert!(font
            .rasterize(font.glyph_id('g'), 32.0)
            .data
            .iter()
            .any(|&a| a > 0));
    }

    #[test]
    fn color_only_families_are_omitted_and_counted() {
        let mut db = FontDatabase::new();
        if db.add_file(Path::new(
            "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
        )) == 0
        {
            return; // colour emoji font not installed here
        }
        let catalog = FontCatalog::from_database(db);
        assert_eq!(catalog.omitted_color_families, 1);
        assert!(catalog.find("Noto Color Emoji").is_none());
        assert!(catalog.families().iter().all(|f| f.embedded));
    }

    #[test]
    fn picker_filter_move_scroll_and_missing_name() {
        let families = sample_families();
        let mut picker = FontPicker::new(0);
        assert_eq!(picker.visible(&families).len(), 6);

        // Filter narrows and selects the first match.
        picker.set_query(&families, "serif".into());
        assert_eq!(picker.visible(&families), vec![1, 5]);
        assert_eq!(picker.selected, 1);
        picker.move_selection(&families, 1);
        assert_eq!(picker.selected, 5);
        picker.move_selection(&families, 10);
        assert_eq!(picker.selected, 5, "clamped at the end");
        picker.move_selection(&families, -10);
        assert_eq!(picker.selected, 1, "clamped at the start");

        // Clearing the query keeps the chosen family (the
        // in-session persistence the GUI relies on).
        picker.set_query(&families, String::new());
        assert_eq!(picker.visible(&families).len(), 6);

        // Exact-name selection is case-insensitive; a missing
        // family leaves the selection untouched.
        assert!(picker.select_name(&families, "liberation mono"));
        assert_eq!(picker.selected, 2);
        assert!(!picker.select_name(&families, "Comic Sans MS"));
        assert_eq!(picker.selected, 2);

        // Scroll keeps the selection in the viewport.
        picker.selected = 5;
        picker.scroll = 0;
        let visible = picker.ensure_visible(&families, 3);
        assert_eq!(visible.len(), 6);
        assert_eq!(picker.scroll, 3);
        picker.selected = 0;
        picker.ensure_visible(&families, 3);
        assert_eq!(picker.scroll, 0);
        picker.scroll_by(&families, 2, 3);
        assert_eq!(picker.scroll, 2);
        picker.scroll_by(&families, 99, 3);
        assert_eq!(picker.scroll, 3, "clamped to last page");
    }

    #[test]
    fn representative_score_prefers_plain_roman() {
        let score = |name: &str| representative_score(Path::new(name), true);
        assert!(score("DejaVuSans.ttf") > score("DejaVuSans-Bold.ttf"));
        assert!(score("NotoSans-Regular.ttf") > score("NotoSans-Italic.ttf"));
        assert!(score("NotoSans-Regular.ttf") > score("NotoSans-Light.ttf"));
        assert!(
            representative_score(Path::new("NotoSansArabic-Regular.ttf"), false)
                < score("NotoSans-Regular.ttf")
        );
    }
}
