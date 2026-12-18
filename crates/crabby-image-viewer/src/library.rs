//! Photo library model: albums, favorites, ratings, tags and
//! search over a flat photo catalog. The gallery module answers
//! "what images sit next to this file"; this module answers the
//! Photos-app questions: "show my albums", "favorites from June",
//! "5-star shots tagged coast". Pure model, clock-free (timestamps
//! are injected Unix seconds), no filesystem access.
//!
//! Curation (favorites, ratings, tags, user albums) round-trips
//! through a versioned text sidecar ([`PhotoLibrary::to_sidecar`]
//! / [`PhotoLibrary::apply_sidecar`]) so the GUI can persist it
//! next to the photos without ever touching the photos.
//!
//! Albums come in two kinds: *smart* groupings derived from the
//! catalog (by folder, by month taken, favorites, top rated) and
//! *user* albums the person curates by hand. Both surface as
//! [`Album`] summaries with a cover photo (first member) so the UI
//! can draw real thumbnails.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct PhotoEntry {
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    /// Unix seconds the photo was taken (EXIF) or modified; 0 =
    /// unknown, grouped under "Undated" rather than dropped.
    pub taken_secs: i64,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub favorite: bool,
    /// 0 = unrated, 1..=5 stars.
    pub rating: u8,
    pub tags: Vec<String>,
}

impl PhotoEntry {
    pub fn new(path: PathBuf, taken_secs: i64) -> Self {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        PhotoEntry {
            id: 0,
            path,
            name,
            taken_secs,
            size_bytes: 0,
            width: 0,
            height: 0,
            favorite: false,
            rating: 0,
            tags: Vec::new(),
        }
    }

    pub fn folder(&self) -> String {
        self.path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Library".to_string())
    }

    pub fn megapixels(&self) -> f64 {
        self.width as f64 * self.height as f64 / 1_000_000.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlbumKind {
    AllPhotos,
    Favorites,
    TopRated,
    Folder,
    Month,
    User,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Album {
    pub name: String,
    pub kind: AlbumKind,
    pub photo_ids: Vec<u64>,
}

impl Album {
    pub fn cover(&self) -> Option<u64> {
        self.photo_ids.first().copied()
    }

    pub fn count_label(&self) -> String {
        match self.photo_ids.len() {
            1 => "1 photo".to_string(),
            n => format!("{n} photos"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PhotoSort {
    #[default]
    NewestFirst,
    OldestFirst,
    Name,
    LargestFirst,
    Rating,
}

/// Search/filter over the catalog: free-text tokens (name, folder,
/// tags) plus facets, mirroring the media library's Query shape.
#[derive(Clone, Debug, Default)]
pub struct PhotoQuery {
    pub text: String,
    pub favorites_only: bool,
    pub min_rating: u8,
    pub tag: Option<String>,
    pub sort: PhotoSort,
}

impl PhotoQuery {
    pub fn text(text: impl Into<String>) -> Self {
        PhotoQuery {
            text: text.into(),
            ..PhotoQuery::default()
        }
    }

    pub fn matches(&self, photo: &PhotoEntry) -> bool {
        if self.favorites_only && !photo.favorite {
            return false;
        }
        if photo.rating < self.min_rating.min(5) {
            return false;
        }
        if let Some(tag) = &self.tag {
            if !photo.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                return false;
            }
        }
        let haystack = format!("{} {} {}", photo.name, photo.folder(), photo.tags.join(" "))
            .to_ascii_lowercase();
        // Token cap: each token scans the haystack per photo, so
        // an unbounded query is a complexity knob (GUI search box
        // included). Extra tokens past 16 are ignored.
        self.text
            .split_whitespace()
            .take(16)
            .all(|token| haystack.contains(&token.to_ascii_lowercase()))
    }
}

#[derive(Clone, Debug, Default)]
pub struct PhotoLibrary {
    photos: Vec<PhotoEntry>,
    user_albums: Vec<Album>,
    next_id: u64,
}

impl PhotoLibrary {
    pub fn new() -> Self {
        PhotoLibrary {
            photos: Vec::new(),
            user_albums: Vec::new(),
            next_id: 1,
        }
    }

    pub fn len(&self) -> usize {
        self.photos.len()
    }

    pub fn is_empty(&self) -> bool {
        self.photos.is_empty()
    }

    pub fn photos(&self) -> &[PhotoEntry] {
        &self.photos
    }

    pub fn get(&self, id: u64) -> Option<&PhotoEntry> {
        self.photos.iter().find(|p| p.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut PhotoEntry> {
        self.photos.iter_mut().find(|p| p.id == id)
    }

    /// Insert, assigning a stable id. Duplicate paths are rejected
    /// (returns the existing id) so rescans are idempotent.
    pub fn insert(&mut self, mut photo: PhotoEntry) -> u64 {
        if let Some(existing) = self.photos.iter().find(|p| p.path == photo.path) {
            return existing.id;
        }
        photo.id = self.next_id;
        self.next_id += 1;
        photo.rating = photo.rating.min(5);
        let id = photo.id;
        self.photos.push(photo);
        id
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.photos.len();
        self.photos.retain(|p| p.id != id);
        for album in &mut self.user_albums {
            album.photo_ids.retain(|p| *p != id);
        }
        self.photos.len() != before
    }

    pub fn set_favorite(&mut self, id: u64, favorite: bool) -> bool {
        match self.get_mut(id) {
            Some(p) => {
                p.favorite = favorite;
                true
            }
            None => false,
        }
    }

    pub fn set_rating(&mut self, id: u64, rating: u8) -> bool {
        match self.get_mut(id) {
            Some(p) => {
                p.rating = rating.min(5);
                true
            }
            None => false,
        }
    }

    /// Add a tag (trimmed, case-insensitively deduplicated).
    /// Count/length capped to what the sidecar round-trips, so
    /// curation can never serialize into an unloadable sidecar.
    pub fn add_tag(&mut self, id: u64, tag: &str) -> bool {
        let tag = tag.trim();
        if tag.is_empty() || tag.chars().count() > 128 {
            return false;
        }
        match self.get_mut(id) {
            Some(p) => {
                if p.tags.len() >= 64 || p.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                    return false;
                }
                p.tags.push(tag.to_string());
                true
            }
            None => false,
        }
    }

    /// Remove a tag (case-insensitive). False when absent.
    pub fn remove_tag(&mut self, id: u64, tag: &str) -> bool {
        match self.get_mut(id) {
            Some(p) => {
                let before = p.tags.len();
                p.tags.retain(|t| !t.eq_ignore_ascii_case(tag.trim()));
                p.tags.len() != before
            }
            None => false,
        }
    }

    /// User albums only (the curated ones), in creation order.
    pub fn user_albums(&self) -> &[Album] {
        &self.user_albums
    }

    /// Serialize curation state as a versioned text sidecar.
    /// One record per line, tab-separated, with `\\`, `\\t` and
    /// `\\n` escaping so paths/tags/album names survive verbatim:
    ///   crabby-library 1
    ///   photo <path> <favorite 0/1> <rating> <tag>...
    ///   album <name> <member path>...
    /// Only photos with curation worth saving are written.
    pub fn to_sidecar(&self) -> String {
        fn esc(s: &str) -> String {
            s.replace('\\', "\\\\")
                .replace('\t', "\\t")
                .replace('\n', "\\n")
        }
        let mut out = String::from("crabby-library 1\n");
        for p in &self.photos {
            if !p.favorite && p.rating == 0 && p.tags.is_empty() {
                continue;
            }
            out.push_str(&format!(
                "photo\t{}\t{}\t{}",
                esc(&p.path.display().to_string()),
                p.favorite as u8,
                p.rating.min(5)
            ));
            for tag in &p.tags {
                out.push('\t');
                out.push_str(&esc(tag));
            }
            out.push('\n');
        }
        for album in &self.user_albums {
            out.push_str(&format!("album\t{}", esc(&album.name)));
            for id in &album.photo_ids {
                if let Some(p) = self.get(*id) {
                    out.push('\t');
                    out.push_str(&esc(&p.path.display().to_string()));
                }
            }
            out.push('\n');
        }
        out
    }

    /// Apply a sidecar written by [`PhotoLibrary::to_sidecar`].
    /// Tolerant by design: unknown paths, malformed lines and a
    /// wrong version header are skipped, never fatal — a stale
    /// sidecar must not block opening the photos. Returns how
    /// many photo records matched a known path.
    pub fn apply_sidecar(&mut self, text: &str) -> usize {
        fn unesc(s: &str) -> String {
            let mut out = String::with_capacity(s.len());
            let mut chars = s.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    match chars.next() {
                        Some('t') => out.push('\t'),
                        Some('n') => out.push('\n'),
                        Some(other) => out.push(other),
                        None => out.push('\\'),
                    }
                } else {
                    out.push(c);
                }
            }
            out
        }
        let mut lines = text.lines();
        match lines.next() {
            Some("crabby-library 1") => {}
            _ => return 0,
        }
        // Caps: a planted sidecar (read is already bounded to
        // 4 MiB) must not force unbounded per-line allocation.
        const MAX_SIDECAR_LINES: usize = 20_000;
        const MAX_FIELDS: usize = 256;
        const MAX_TAGS: usize = 64;
        const MAX_ALBUM_MEMBERS: usize = 5_000;
        const MAX_FIELD_BYTES: usize = 4096;
        // Index paths once: a linear find per record/member is
        // quadratic (20k lines x gallery size) on a planted
        // sidecar. Album membership likewise via a seen-set.
        let by_path: std::collections::HashMap<PathBuf, usize> = self
            .photos
            .iter()
            .enumerate()
            .map(|(i, p)| (p.path.clone(), i))
            .collect();
        let mut applied = 0;
        for line in lines.take(MAX_SIDECAR_LINES) {
            if line.len() > MAX_FIELD_BYTES * 4 {
                continue;
            }
            let fields: Vec<String> = line
                .split('\t')
                .take(MAX_FIELDS)
                .map(|f| {
                    let mut end = f.len().min(MAX_FIELD_BYTES);
                    while end > 0 && !f.is_char_boundary(end) {
                        end -= 1;
                    }
                    unesc(&f[..end])
                })
                .collect();
            match fields.first().map(String::as_str) {
                Some("photo") if fields.len() >= 4 => {
                    let path = PathBuf::from(&fields[1]);
                    if let Some(&idx) = by_path.get(&path) {
                        let photo = &mut self.photos[idx];
                        photo.favorite = fields[2] == "1";
                        photo.rating = fields[3].parse::<u8>().unwrap_or(0).min(5);
                        photo.tags = fields[4..]
                            .iter()
                            .filter(|t| !t.trim().is_empty())
                            .take(MAX_TAGS)
                            .cloned()
                            .collect();
                        applied += 1;
                    }
                }
                Some("album") if fields.len() >= 2 => {
                    let name = fields[1].trim().to_string();
                    if name.is_empty() {
                        continue;
                    }
                    self.create_album(&name);
                    // Resolve members through the index and add
                    // directly (add_to_album rescans albums and
                    // members per call: quadratic on a planted
                    // sidecar with many album lines).
                    let member_ids: Vec<u64> = fields[2..]
                        .iter()
                        .take(MAX_ALBUM_MEMBERS)
                        .filter_map(|member| {
                            by_path
                                .get(&PathBuf::from(member))
                                .map(|&idx| self.photos[idx].id)
                        })
                        .collect();
                    if let Some(album) = self
                        .user_albums
                        .iter_mut()
                        .find(|a| a.name.eq_ignore_ascii_case(&name))
                    {
                        let mut seen: std::collections::HashSet<u64> =
                            album.photo_ids.iter().copied().collect();
                        for id in member_ids {
                            if album.photo_ids.len() >= MAX_ALBUM_MEMBERS {
                                break;
                            }
                            if seen.insert(id) {
                                album.photo_ids.push(id);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        applied
    }

    pub fn search<'a>(&'a self, query: &PhotoQuery) -> Vec<&'a PhotoEntry> {
        let mut out: Vec<&PhotoEntry> = self.photos.iter().filter(|p| query.matches(p)).collect();
        match query.sort {
            PhotoSort::NewestFirst => {
                out.sort_by(|a, b| b.taken_secs.cmp(&a.taken_secs).then(a.name.cmp(&b.name)))
            }
            PhotoSort::OldestFirst => {
                out.sort_by(|a, b| a.taken_secs.cmp(&b.taken_secs).then(a.name.cmp(&b.name)))
            }
            PhotoSort::Name => out.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            }),
            PhotoSort::LargestFirst => out.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes)),
            PhotoSort::Rating => out.sort_by(|a, b| {
                b.rating
                    .cmp(&a.rating)
                    .then(b.taken_secs.cmp(&a.taken_secs))
            }),
        }
        out
    }

    /// All albums for the Albums surface: All Photos, Favorites and
    /// Top Rated (only when non-empty), one per folder, one per
    /// month taken (newest first), then user albums.
    pub fn albums(&self) -> Vec<Album> {
        let mut albums = Vec::new();
        let taken: std::collections::HashMap<u64, i64> =
            self.photos.iter().map(|p| (p.id, p.taken_secs)).collect();
        let by_newest = |ids: &mut Vec<u64>, _photos: &[PhotoEntry]| {
            ids.sort_by(|a, b| taken.get(b).unwrap_or(&0).cmp(taken.get(a).unwrap_or(&0)));
        };
        let mut all: Vec<u64> = self.photos.iter().map(|p| p.id).collect();
        by_newest(&mut all, &self.photos);
        albums.push(Album {
            name: "All Photos".into(),
            kind: AlbumKind::AllPhotos,
            photo_ids: all,
        });
        let mut favorites: Vec<u64> = self
            .photos
            .iter()
            .filter(|p| p.favorite)
            .map(|p| p.id)
            .collect();
        if !favorites.is_empty() {
            by_newest(&mut favorites, &self.photos);
            albums.push(Album {
                name: "Favorites".into(),
                kind: AlbumKind::Favorites,
                photo_ids: favorites,
            });
        }
        let mut top: Vec<u64> = self
            .photos
            .iter()
            .filter(|p| p.rating >= 4)
            .map(|p| p.id)
            .collect();
        if !top.is_empty() {
            by_newest(&mut top, &self.photos);
            albums.push(Album {
                name: "Top Rated".into(),
                kind: AlbumKind::TopRated,
                photo_ids: top,
            });
        }
        // Folders, alphabetical.
        let mut folders: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for p in &self.photos {
            folders.entry(p.folder()).or_default().push(p.id);
        }
        for (name, mut ids) in folders {
            by_newest(&mut ids, &self.photos);
            albums.push(Album {
                name,
                kind: AlbumKind::Folder,
                photo_ids: ids,
            });
        }
        // Months, newest first; undated last.
        let mut months: BTreeMap<(i64, u32), Vec<u64>> = BTreeMap::new();
        let mut undated: Vec<u64> = Vec::new();
        for p in &self.photos {
            if p.taken_secs <= 0 {
                undated.push(p.id);
            } else {
                months
                    .entry(year_month(p.taken_secs))
                    .or_default()
                    .push(p.id);
            }
        }
        for ((year, month), mut ids) in months.into_iter().rev() {
            by_newest(&mut ids, &self.photos);
            albums.push(Album {
                name: format!("{} {}", month_name(month), year),
                kind: AlbumKind::Month,
                photo_ids: ids,
            });
        }
        if !undated.is_empty() {
            albums.push(Album {
                name: "Undated".into(),
                kind: AlbumKind::Month,
                photo_ids: undated,
            });
        }
        albums.extend(self.user_albums.iter().cloned());
        albums
    }

    /// Create a user album; duplicate names (case-insensitive) are
    /// rejected so the Albums surface stays unambiguous.
    pub fn create_album(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > 128
            || self.user_albums.len() >= 1024
            || self
                .user_albums
                .iter()
                .any(|a| a.name.eq_ignore_ascii_case(name))
        {
            return false;
        }
        self.user_albums.push(Album {
            name: name.to_string(),
            kind: AlbumKind::User,
            photo_ids: Vec::new(),
        });
        true
    }

    pub fn add_to_album(&mut self, album_name: &str, photo_id: u64) -> bool {
        if self.get(photo_id).is_none() {
            return false;
        }
        match self
            .user_albums
            .iter_mut()
            .find(|a| a.name.eq_ignore_ascii_case(album_name))
        {
            Some(album) => {
                if album.photo_ids.contains(&photo_id) {
                    return false;
                }
                album.photo_ids.push(photo_id);
                true
            }
            None => false,
        }
    }

    pub fn remove_from_album(&mut self, album_name: &str, photo_id: u64) -> bool {
        match self
            .user_albums
            .iter_mut()
            .find(|a| a.name.eq_ignore_ascii_case(album_name))
        {
            Some(album) => {
                let before = album.photo_ids.len();
                album.photo_ids.retain(|p| *p != photo_id);
                album.photo_ids.len() != before
            }
            None => false,
        }
    }

    pub fn delete_album(&mut self, album_name: &str) -> bool {
        let before = self.user_albums.len();
        self.user_albums
            .retain(|a| !a.name.eq_ignore_ascii_case(album_name));
        self.user_albums.len() != before
    }

    /// Tag cloud: (tag, count), most-used first.
    pub fn tags(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut seen: HashSet<(u64, String)> = HashSet::new();
        for p in &self.photos {
            for tag in &p.tags {
                let key = tag.to_ascii_lowercase();
                if seen.insert((p.id, key.clone())) {
                    *counts.entry(key).or_default() += 1;
                }
            }
        }
        let mut out: Vec<(String, usize)> = counts.into_iter().collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out
    }

    /// Library totals for the status line.
    pub fn totals(&self) -> (usize, u64, usize) {
        (
            self.photos.len(),
            self.photos.iter().map(|p| p.size_bytes).sum(),
            self.photos.iter().filter(|p| p.favorite).count(),
        )
    }
}

/// (year, month 1..=12) in UTC from Unix seconds, via the
/// civil-from-days algorithm (no date crate).
pub fn year_month(secs: i64) -> (i64, u32) {
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32)
}

pub fn month_name(month: u32) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        _ => "December",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lib() -> PhotoLibrary {
        let mut lib = PhotoLibrary::new();
        // 2026-01-01 and 2025-06-01 UTC, plus an undated shot.
        let mut a = PhotoEntry::new(PathBuf::from("/pics/Coast/dusk.jpg"), 1_767_225_600);
        a.favorite = true;
        a.rating = 5;
        a.tags = vec!["coast".into(), "sunset".into()];
        a.size_bytes = 4_000_000;
        let mut b = PhotoEntry::new(PathBuf::from("/pics/Coast/lagoon.jpg"), 1_767_225_600);
        b.rating = 4;
        b.tags = vec!["coast".into()];
        let c = PhotoEntry::new(PathBuf::from("/pics/Alps/peak.jpg"), 1_749_945_600);
        let d = PhotoEntry::new(PathBuf::from("/pics/scan.jpg"), 0);
        lib.insert(a);
        lib.insert(b);
        lib.insert(c);
        lib.insert(d);
        lib
    }

    #[test]
    fn albums_group_folders_months_and_smart() {
        let lib = lib();
        let albums = lib.albums();
        let names: Vec<&str> = albums.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names[0], "All Photos");
        assert!(names.contains(&"Favorites"));
        assert!(names.contains(&"Top Rated"));
        assert!(names.contains(&"Coast"));
        assert!(names.contains(&"Alps"));
        assert!(names.contains(&"Undated"));
        // A December 2025/2026 month album exists (exact year from
        // the injected timestamp, not the wall clock).
        assert!(names.iter().any(|n| n.starts_with("January")));
        let coast = albums.iter().find(|a| a.name == "Coast").unwrap();
        assert_eq!(coast.photo_ids.len(), 2);
        assert!(coast.cover().is_some());
        assert_eq!(coast.count_label(), "2 photos");
    }

    #[test]
    fn insert_dedupes_and_user_albums_curate() {
        let mut lib = lib();
        let again = PhotoEntry::new(PathBuf::from("/pics/Coast/dusk.jpg"), 0);
        let id = lib.insert(again);
        assert_eq!(lib.len(), 4);
        assert!(lib.create_album("Best of 2026"));
        assert!(!lib.create_album("best of 2026")); // duplicate name
        assert!(lib.add_to_album("Best of 2026", id));
        assert!(!lib.add_to_album("Best of 2026", id)); // already in
        assert!(!lib.add_to_album("Nope", id));
        assert!(lib.remove_from_album("Best of 2026", id));
        assert!(lib.delete_album("Best of 2026"));
        // Removing a photo prunes it from user albums.
        assert!(lib.create_album("Keepers"));
        assert!(lib.add_to_album("Keepers", id));
        assert!(lib.remove(id));
        let keepers = lib
            .albums()
            .into_iter()
            .find(|a| a.name == "Keepers")
            .unwrap();
        assert!(keepers.photo_ids.is_empty());
    }

    #[test]
    fn search_facets_tags_and_sort() {
        let mut lib = lib();
        let hits = lib.search(&PhotoQuery::text("coast sunset"));
        assert_eq!(hits.len(), 1);
        let hits = lib.search(&PhotoQuery {
            favorites_only: true,
            ..PhotoQuery::default()
        });
        assert_eq!(hits.len(), 1);
        let hits = lib.search(&PhotoQuery {
            min_rating: 4,
            sort: PhotoSort::Rating,
            ..PhotoQuery::default()
        });
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].rating, 5);
        let id = hits[1].id;
        assert!(lib.add_tag(id, "Sunset"));
        assert!(!lib.add_tag(id, "sunset")); // case-insensitive dupe
        let tags = lib.tags();
        assert_eq!(tags[0], ("coast".to_string(), 2));
        assert!(lib.set_rating(id, 9));
        assert_eq!(lib.get(id).unwrap().rating, 5); // clamped
        assert_eq!(lib.totals().0, 4);
    }

    #[test]
    fn sidecar_round_trips_curation_and_tolerates_stale_paths() {
        let mut lib = lib();
        assert!(lib.create_album("Keepers"));
        let dusk = lib.photos()[0].id;
        assert!(lib.add_to_album("Keepers", dusk));
        let text = lib.to_sidecar();
        assert!(text.starts_with("crabby-library 1\n"));
        // Fresh catalog over the same paths, plus a stale record.
        let mut fresh = PhotoLibrary::new();
        for p in lib.photos() {
            let mut e = PhotoEntry::new(p.path.clone(), p.taken_secs);
            e.size_bytes = p.size_bytes;
            fresh.insert(e);
        }
        let stale = format!("{text}photo\t/gone/nope.jpg\t1\t5\tghost\nbogus line\n");
        assert_eq!(fresh.apply_sidecar(&stale), 2);
        assert!(fresh.photos()[0].favorite);
        assert_eq!(fresh.photos()[0].rating, 5);
        assert_eq!(fresh.photos()[0].tags, vec!["coast", "sunset"]);
        let keepers = fresh
            .user_albums()
            .iter()
            .find(|a| a.name == "Keepers")
            .unwrap();
        assert_eq!(keepers.photo_ids.len(), 1);
        // Wrong version is a no-op, not a panic.
        assert_eq!(fresh.apply_sidecar("crabby-library 99\n"), 0);
        // remove_tag is case-insensitive.
        let id = fresh.photos()[0].id;
        assert!(fresh.remove_tag(id, "SUNSET"));
        assert!(!fresh.remove_tag(id, "sunset"));
    }

    #[test]
    fn year_month_known_dates() {
        assert_eq!(year_month(0), (1970, 1));
        assert_eq!(year_month(1_767_225_600), (2026, 1)); // 2026-01-01 UTC
        assert_eq!(month_name(12), "December");
    }
}
