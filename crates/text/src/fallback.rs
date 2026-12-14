//! Font discovery and per-glyph fallback (std only).
//!
//! [`FontDatabase`] scans font directories, probing each
//! `.ttf`/`.otf`/`.ttc` file's `cmap` coverage and family name
//! (every face of a collection registers separately) without
//! keeping the bytes;
//! fonts are loaded lazily on first use and cached. Resolution picks,
//! in order: the caller's preferred families, then any font covering
//! the character (color-emoji fonts only for emoji code points, and
//! preferred there). [`FontDatabase::shape`] shapes mixed-script text
//! into per-font runs: grapheme clusters stay together, emoji ZWJ
//! sequences resolve to a single ligature glyph when the emoji font
//! provides one (Noto Color Emoji does, via `ccmp`), and each run is
//! shaped with that font's ligatures/Arabic forms/kerning.
//!
//! CFF-flavored fonts/faces (`.otf` with `OTTO`, the CID-keyed
//! faces in Linux's NotoSansCJK `.ttc`) load through the Type 2
//! charstring interpreter, as do glyf `.ttc` faces (Windows/macOS
//! CJK fonts). Honest limits: there is
//! no fontconfig integration (no alias/substitution rules, no weight/
//! style matching beyond family preference order); color-bitmap emoji
//! glyphs resolve and measure but rasterize empty until CBDT decoding.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::font::{Font, GlyphId};
use crate::segment::graphemes;
use crate::shaping::{ShapedGlyph, Shaper};

/// One probed font face (a plain file, or one face of a collection).
pub struct FontFace {
    pub path: PathBuf,
    /// Face index within a `.ttc` collection (0 for a plain font).
    pub index: usize,
    pub family: Option<String>,
    /// Merged cmap coverage ranges.
    pub coverage: Vec<(u32, u32)>,
    pub is_color_bitmap: bool,
    pub is_variable: bool,
    loaded: Option<(Font, Shaper)>,
}

impl FontFace {
    fn covers(&self, cp: u32) -> bool {
        self.coverage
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

    /// Load (once) and return the font + its shaper.
    pub fn load(&mut self) -> Option<(&Font, &Shaper)> {
        if self.loaded.is_none() {
            let bytes = std::fs::read(&self.path).ok()?;
            let font = Font::load_face(bytes, self.index).ok()?;
            let shaper = Shaper::from_font(&font);
            self.loaded = Some((font, shaper));
        }
        self.loaded.as_ref().map(|(f, s)| (f, s))
    }
}

/// Emoji-ish code points prefer color fonts.
fn is_emoji_cp(cp: u32) -> bool {
    matches!(cp,
        0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2300..=0x23FF
        | 0x2B00..=0x2BFF | 0xFE0F | 0x200D)
}

/// A set of probed fonts with lazy loading and fallback resolution.
#[derive(Default)]
pub struct FontDatabase {
    faces: Vec<FontFace>,
    /// Family names in preference order (case-insensitive substring).
    preferences: Vec<String>,
    resolve_cache: HashMap<char, Option<usize>>,
}

impl FontDatabase {
    pub fn new() -> Self {
        Self::default()
    }

    /// Database over the usual system font directories for this OS.
    pub fn system() -> Self {
        let mut db = Self::new();
        for dir in system_font_dirs() {
            db.scan_dir(&dir);
        }
        db
    }

    /// Preferred families, most preferred first (e.g. `["Noto Sans",
    /// "DejaVu Sans"]`). Matching is case-insensitive substring on the
    /// family name.
    pub fn set_preferences(&mut self, families: &[&str]) {
        self.preferences = families.iter().map(|s| s.to_lowercase()).collect();
        self.resolve_cache.clear();
    }

    pub fn face_count(&self) -> usize {
        self.faces.len()
    }
    pub fn faces(&self) -> &[FontFace] {
        &self.faces
    }
    pub fn face_mut(&mut self, index: usize) -> Option<&mut FontFace> {
        self.faces.get_mut(index)
    }

    /// Probe one font file, registering every loadable face (a
    /// `.ttc` collection contributes one face per loadable member).
    /// Returns how many faces were added (0 for corrupt files).
    pub fn add_file(&mut self, path: &Path) -> usize {
        let Ok(bytes) = std::fs::read(path) else {
            return 0;
        };
        let mut added = 0;
        for font in Font::load_faces(bytes) {
            self.faces.push(FontFace {
                path: path.to_path_buf(),
                index: font.face_index(),
                family: font.family_name(),
                coverage: font.coverage(),
                is_color_bitmap: font.is_color_bitmap(),
                is_variable: font.is_variable(),
                loaded: None,
            });
            added += 1;
        }
        if added > 0 {
            self.resolve_cache.clear();
        }
        added
    }

    /// Recursively scan a directory for `.ttf`/`.otf`/`.ttc`/`.otc`
    /// files.
    /// Returns how many faces were added.
    pub fn scan_dir(&mut self, dir: &Path) -> usize {
        let mut added = 0;
        let mut stack = vec![dir.to_path_buf()];
        while let Some(current) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&current) else {
                continue;
            };
            let mut paths: Vec<PathBuf> =
                entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
            paths.sort();
            for path in paths {
                if path.is_dir() {
                    stack.push(path);
                } else if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map_or(false, |e| {
                        ["ttf", "otf", "ttc", "otc"]
                            .iter()
                            .any(|ext| e.eq_ignore_ascii_case(ext))
                    })
                {
                    added += self.add_file(&path);
                }
            }
        }
        added
    }

    fn preference_rank(&self, face: &FontFace) -> usize {
        let Some(family) = &face.family else {
            return self.preferences.len() + 1;
        };
        let family = family.to_lowercase();
        self.preferences
            .iter()
            .position(|p| family.contains(p.as_str()))
            .unwrap_or(self.preferences.len())
    }

    /// Index of the best face for `ch`, if any covers it. Exact glyph
    /// presence is verified on load (cmap ranges can over-report).
    pub fn resolve(&mut self, ch: char) -> Option<usize> {
        if let Some(cached) = self.resolve_cache.get(&ch) {
            return *cached;
        }
        let cp = ch as u32;
        let emoji = is_emoji_cp(cp);
        let mut candidates: Vec<usize> = self
            .faces
            .iter()
            .enumerate()
            .filter(|(_, f)| f.covers(cp))
            .map(|(i, _)| i)
            .collect();
        candidates.sort_by_key(|&i| {
            let face = &self.faces[i];
            (
                // Emoji: color fonts first. Text: color fonts last.
                if emoji == face.is_color_bitmap { 0 } else { 1 },
                self.preference_rank(face),
                i,
            )
        });
        let mut result = None;
        for idx in candidates {
            let has = self
                .faces
                .get_mut(idx)
                .and_then(|f| f.load())
                .map_or(false, |(font, _)| font.has_glyph(ch));
            if has {
                result = Some(idx);
                break;
            }
        }
        self.resolve_cache.insert(ch, result);
        result
    }

    /// Shape mixed text into per-font runs. Grapheme clusters are kept
    /// in one font where possible; emoji ZWJ sequences become a single
    /// ligature glyph when available. Unresolvable characters use the
    /// first preferred/any face's `.notdef` (or are dropped if the
    /// database is empty).
    pub fn shape(&mut self, text: &str) -> Vec<FallbackRun> {
        // Assign each grapheme cluster to a face.
        let mut assignments: Vec<(usize, usize, usize)> = Vec::new(); // (face, byte_start, byte_end)
        let mut byte = 0usize;
        for cluster in graphemes(text) {
            let start = byte;
            byte += cluster.len();
            let face = self.resolve_cluster(cluster);
            match assignments.last_mut() {
                Some(last) if Some(last.0) == face && last.2 == start => {
                    last.2 = byte;
                }
                _ => {
                    if let Some(face) = face {
                        assignments.push((face, start, byte));
                    }
                }
            }
        }
        let mut runs = Vec::with_capacity(assignments.len());
        for (face_idx, start, end) in assignments {
            let slice = &text[start..end];
            let Some(face) = self.faces.get_mut(face_idx) else {
                continue;
            };
            let Some((font, shaper)) = face.load() else {
                continue;
            };
            let mut glyphs = shaper.shape(font, slice);
            for g in glyphs.iter_mut() {
                g.cluster += start;
            }
            runs.push(FallbackRun {
                face: face_idx,
                glyphs,
            });
        }
        runs
    }

    /// Face for a whole grapheme cluster: prefer a face covering every
    /// code point (so ZWJ emoji / combining sequences stay together),
    /// else the face for the first non-mark character.
    fn resolve_cluster(&mut self, cluster: &str) -> Option<usize> {
        let chars: Vec<char> = cluster.chars().collect();
        if chars.len() > 1 {
            // Try faces covering the base char, check full coverage.
            if let Some(base_face) = self.resolve(chars[0]) {
                let covers_all = chars.iter().all(|&c| {
                    self.faces[base_face].covers(c as u32) || matches!(c, '\u{200D}' | '\u{FE0F}')
                });
                if covers_all {
                    return Some(base_face);
                }
            }
            // Search any face covering all code points.
            let mut candidates: Vec<usize> = self
                .faces
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    chars
                        .iter()
                        .all(|&c| f.covers(c as u32) || matches!(c, '\u{200D}' | '\u{FE0F}'))
                })
                .map(|(i, _)| i)
                .collect();
            candidates.sort_by_key(|&i| (self.preference_rank(&self.faces[i]), i));
            if let Some(&idx) = candidates.first() {
                return Some(idx);
            }
        }
        chars.first().and_then(|&c| self.resolve(c))
    }

    /// Total shaped width in pixels, summing runs (each scaled by its
    /// own units-per-em).
    pub fn measure(&mut self, text: &str, pixel_size: f32) -> f32 {
        let runs = self.shape(text);
        let mut total = 0.0;
        for run in runs {
            if let Some(face) = self.faces.get_mut(run.face) {
                if let Some((font, _)) = face.load() {
                    let scale = pixel_size / font.units_per_em() as f32;
                    total += run.glyphs.iter().map(|g| g.x_advance).sum::<f32>() * scale;
                }
            }
        }
        total
    }
}

/// A run of glyphs shaped with one face.
#[derive(Debug, Clone, PartialEq)]
pub struct FallbackRun {
    /// Index into `FontDatabase::faces`.
    pub face: usize,
    pub glyphs: Vec<ShapedGlyph>,
}

impl FallbackRun {
    pub fn glyph_ids(&self) -> Vec<GlyphId> {
        self.glyphs.iter().map(|g| g.glyph).collect()
    }
}

/// Usual font directories per OS.
pub fn system_font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(target_os = "windows") {
        if let Ok(windir) = std::env::var("WINDIR") {
            dirs.push(PathBuf::from(windir).join("Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        dirs.push(PathBuf::from("/Library/Fonts"));
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(PathBuf::from(home).join("Library/Fonts"));
        }
    } else {
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        // NixOS/Nix profiles keep fonts outside /usr: the system
        // profile, the per-user profile, and whatever XDG_DATA_DIRS
        // advertises (which on NixOS covers both, plus any font
        // package a wrapper adds). Without these the Nix package
        // rendered blank text.
        dirs.push(PathBuf::from("/run/current-system/sw/share/fonts"));
        if let Ok(xdg) = std::env::var("XDG_DATA_DIRS") {
            dirs.extend(xdg_font_dirs(&xdg));
        }
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(PathBuf::from(&home).join(".nix-profile/share/fonts"));
            dirs.push(PathBuf::from(&home).join(".fonts"));
            dirs.push(PathBuf::from(home).join(".local/share/fonts"));
        }
    }
    dirs.dedup();
    dirs
}

/// `<entry>/fonts` for each absolute entry of an `XDG_DATA_DIRS`
/// value (colon-separated; empty/relative entries are ignored, per
/// the XDG base-directory spec).
pub fn xdg_font_dirs(value: &str) -> Vec<PathBuf> {
    value
        .split(':')
        .filter(|entry| entry.starts_with('/'))
        .map(|entry| PathBuf::from(entry).join("fonts"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> Option<FontDatabase> {
        let mut db = FontDatabase::new();
        let mut added = 0;
        for path in [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansDevanagari-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
        ] {
            added += db.add_file(Path::new(path));
        }
        if added < 3 {
            return None;
        }
        db.set_preferences(&["Noto Sans", "DejaVu Sans", "Noto Color Emoji"]);
        Some(db)
    }

    #[test]
    fn resolves_per_script() {
        let Some(mut db) = test_db() else { return };
        let latin = db.resolve('A').expect("latin resolves");
        assert!(db.faces()[latin]
            .family
            .as_deref()
            .unwrap_or("")
            .contains("Noto"));
        let arabic = db.resolve('\u{0628}').expect("arabic resolves");
        assert_ne!(arabic, latin);
        let deva = db.resolve('\u{0915}').expect("devanagari resolves");
        assert_ne!(deva, latin);
        // Emoji prefer the color font even though DejaVu covers some.
        if let Some(emoji) = db.resolve('\u{1F600}') {
            assert!(
                db.faces()[emoji].is_color_bitmap,
                "emoji should resolve to color font, got {:?}",
                db.faces()[emoji].family
            );
        }
    }

    #[test]
    fn shapes_mixed_runs_and_emoji_zwj() {
        let Some(mut db) = test_db() else { return };
        // Latin + Arabic + Latin => at least 2 runs, clusters preserved.
        let runs = db.shape("Hi \u{0628}\u{0627} ok");
        assert!(runs.len() >= 2, "runs: {runs:?}");
        let total_glyphs: usize = runs.iter().map(|r| r.glyphs.len()).sum();
        assert!(total_glyphs >= 6);
        // Arabic run glyphs are form-substituted (not .notdef).
        assert!(runs.iter().all(|r| r.glyphs.iter().all(|g| g.glyph != 0)));
        // Emoji ZWJ sequence: 👨‍👩‍👧 family. One cluster; ideally one
        // ligature glyph from the emoji font.
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let runs = db.shape(family);
        assert_eq!(runs.len(), 1, "family emoji one run: {runs:?}");
        assert!(
            db.faces()[runs[0].face].is_color_bitmap,
            "family emoji in color font"
        );
        assert_eq!(
            runs[0].glyphs.len(),
            1,
            "ZWJ sequence is one ligature glyph: {:?}",
            runs[0].glyphs
        );
        assert!(runs[0].glyphs.iter().all(|g| g.cluster == 0));
        // Measure is positive and finite.
        let w = db.measure("Hello \u{0628}\u{0627}", 16.0);
        assert!(w > 0.0 && w.is_finite());
    }

    #[test]
    fn scan_dir_finds_dejavu() {
        let mut db = FontDatabase::new();
        let added = db.scan_dir(Path::new("/usr/share/fonts/truetype/dejavu"));
        if added == 0 {
            return; // fonts not installed in this environment
        }
        assert!(added >= 4);
        assert!(db.resolve('A').is_some());
    }
    #[test]
    fn collection_file_registers_each_face() {
        use crate::font::ttc_tests::{build_ttc, dejavu_pair, FaceSpec};
        let Some((regular, bold)) = dejavu_pair() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("crabby-ttc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("DejaVu.ttc");
        std::fs::write(
            &path,
            build_ttc(&[FaceSpec::Embed(&regular), FaceSpec::Embed(&bold)]),
        )
        .unwrap();

        let mut db = FontDatabase::new();
        assert_eq!(db.add_file(&path), 2, "both collection faces register");
        assert_eq!(db.face_count(), 2);
        assert_eq!(db.faces()[0].index, 0);
        assert_eq!(db.faces()[1].index, 1);
        assert_eq!(db.faces()[0].family.as_deref(), Some("DejaVu Sans"));
        // Lazy load re-reads the collection and picks the right face.
        let (font, _) = db.face_mut(1).unwrap().load().expect("bold face loads");
        assert!(font.full_name().unwrap_or_default().contains("Bold"));
        assert!(db.resolve('A').is_some());
        let runs = db.shape("Hi");
        assert_eq!(runs.len(), 1);
        assert!(runs[0].glyphs.iter().all(|g| g.glyph != 0));

        // Directory scan picks up .ttc files too.
        let mut scanned = FontDatabase::new();
        assert_eq!(scanned.scan_dir(&dir), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xdg_font_dirs_keeps_absolute_entries_only() {
        // NixOS shape: system + user profiles, plus junk to drop.
        let dirs = xdg_font_dirs(
            "/run/current-system/sw/share:/home/u/.nix-profile/share:relative::/nix/store/x-dejavu/share",
        );
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/run/current-system/sw/share/fonts"),
                PathBuf::from("/home/u/.nix-profile/share/fonts"),
                PathBuf::from("/nix/store/x-dejavu/share/fonts"),
            ]
        );
        assert!(xdg_font_dirs("").is_empty());
    }
}
