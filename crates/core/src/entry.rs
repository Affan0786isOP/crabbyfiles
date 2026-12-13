//! Directory enumeration, entry metadata, sorting, standard places,
//! and folder-size calculation.

use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Coarse file classification used for icons, grouping, and type sorting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Folder,
    Image,
    Video,
    Audio,
    Document,
    Spreadsheet,
    Presentation,
    Archive,
    Code,
    Text,
    Executable,
    Link,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Folder => "Folder",
            Kind::Image => "Image",
            Kind::Video => "Video",
            Kind::Audio => "Audio",
            Kind::Document => "Document",
            Kind::Spreadsheet => "Spreadsheet",
            Kind::Presentation => "Presentation",
            Kind::Archive => "Archive",
            Kind::Code => "Code",
            Kind::Text => "Text",
            Kind::Executable => "Executable",
            Kind::Link => "Link",
            Kind::Other => "File",
        }
    }

    pub fn from_extension(ext: &str) -> Kind {
        // Lowercase into a stack buffer: this runs per directory entry,
        // and extensions are short. Longer inputs cannot match anyway.
        let mut buf = [0u8; 16];
        if ext.len() > buf.len() || !ext.is_ascii() {
            return Kind::Other;
        }
        buf[..ext.len()].copy_from_slice(ext.as_bytes());
        buf[..ext.len()].make_ascii_lowercase();
        match std::str::from_utf8(&buf[..ext.len()]).unwrap_or("") {
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "tif" | "tiff"
            | "avif" | "heic" => Kind::Image,
            "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "flv" | "m4v" => Kind::Video,
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" => Kind::Audio,
            "pdf" | "doc" | "docx" | "odt" | "rtf" | "epub" => Kind::Document,
            "xls" | "xlsx" | "ods" | "csv" | "tsv" => Kind::Spreadsheet,
            "ppt" | "pptx" | "odp" | "key" => Kind::Presentation,
            "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" => Kind::Archive,
            "rs" | "c" | "h" | "cpp" | "hpp" | "py" | "js" | "ts" | "tsx" | "jsx" | "go"
            | "java" | "kt" | "swift" | "rb" | "php" | "html" | "css" | "sh" | "toml" | "yaml"
            | "yml" | "json" | "xml" => Kind::Code,
            "txt" | "md" | "log" | "ini" | "cfg" => Kind::Text,
            "exe" | "msi" | "dll" | "so" | "dylib" | "appimage" | "deb" | "rpm" => Kind::Executable,
            "lnk" | "url" => Kind::Link,
            _ => Kind::Other,
        }
    }
}

/// One file or folder in a listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_hidden: bool,
    /// File size in bytes; 0 for folders (use [`folder_size`] explicitly).
    pub size: u64,
    /// Modification time as Unix seconds; 0 if unavailable.
    pub modified_unix: i64,
    pub kind: Kind,
    /// Lowercase extension without the dot; empty when none.
    pub extension: String,
}

impl Entry {
    pub fn from_path(path: &Path) -> io::Result<Entry> {
        let meta = fs::symlink_metadata(path)?;
        Ok(Entry::from_metadata(path.to_path_buf(), &meta))
    }

    pub fn from_metadata(path: PathBuf, meta: &fs::Metadata) -> Entry {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        Entry::from_parts(path, name, meta)
    }

    pub(crate) fn from_parts(path: PathBuf, name: String, meta: &fs::Metadata) -> Entry {
        let is_symlink = meta.file_type().is_symlink();
        // For symlinks, report the target's dir-ness when resolvable.
        let is_dir = if is_symlink {
            fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false)
        } else {
            meta.is_dir()
        };
        let extension = match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => ext.to_ascii_lowercase(),
            _ => String::new(),
        };
        let kind = if is_dir {
            Kind::Folder
        } else if is_symlink && extension.is_empty() {
            Kind::Link
        } else {
            Kind::from_extension(&extension)
        };
        let modified_unix = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Entry {
            is_hidden: is_hidden(&path, &name, meta),
            name,
            path,
            is_dir,
            is_symlink,
            size: if is_dir { 0 } else { meta.len() },
            modified_unix,
            kind,
            extension,
        }
    }

    pub fn size_label(&self) -> String {
        if self.is_dir {
            "—".to_string()
        } else {
            format_size(self.size)
        }
    }
}

fn is_hidden(path: &Path, name: &str, _meta: &fs::Metadata) -> bool {
    if name.starts_with('.') && name.len() > 1 {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        if _meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0 {
            return true;
        }
    }
    let _ = path;
    false
}

/// A directory listing: entries plus navigation context.
#[derive(Debug, Clone)]
pub struct Listing {
    pub path: PathBuf,
    pub parent: Option<PathBuf>,
    pub entries: Vec<Entry>,
    /// Entries that could not be stat'ed and were skipped.
    pub skipped: usize,
}

impl Listing {
    pub fn total_count(&self) -> usize {
        self.entries.len()
    }

    pub fn visible(&self, show_hidden: bool) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|e| show_hidden || !e.is_hidden)
            .collect()
    }
}

/// Enumerate a directory. Unreadable entries are counted in `skipped`
/// rather than failing the whole listing.
pub fn list_directory(path: &Path) -> io::Result<Listing> {
    let mut entries = Vec::new();
    let mut skipped = 0usize;
    for item in fs::read_dir(path)? {
        match item {
            Ok(dir_entry) => match dir_entry.metadata() {
                // DirEntry::metadata does not traverse symlinks.
                Ok(meta) => {
                    let name = dir_entry.file_name().to_string_lossy().into_owned();
                    entries.push(Entry::from_parts(dir_entry.path(), name, &meta));
                }
                Err(_) => skipped += 1,
            },
            Err(_) => skipped += 1,
        }
    }
    Ok(Listing {
        parent: path.parent().map(|p| p.to_path_buf()),
        path: path.to_path_buf(),
        entries,
        skipped,
    })
}

/// Sort keys for listings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Type,
    Size,
    Modified,
}

impl SortKey {
    pub fn from_str(s: &str) -> Option<SortKey> {
        match s.to_ascii_lowercase().as_str() {
            "name" => Some(SortKey::Name),
            "type" | "kind" => Some(SortKey::Type),
            "size" => Some(SortKey::Size),
            "modified" | "date" => Some(SortKey::Modified),
            _ => None,
        }
    }
}

/// Natural-order string comparison: embedded digit runs compare numerically
/// (`file2` < `file10`), case-insensitively.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    // Allocation-free: this is the sort comparator, so it runs
    // O(n log n) times on large folders.
    let (mut a, mut b) = (a, b);
    loop {
        let (Some(ca), Some(cb)) = (a.chars().next(), b.chars().next()) else {
            break;
        };
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let run_a = a.bytes().take_while(u8::is_ascii_digit).count();
            let run_b = b.bytes().take_while(u8::is_ascii_digit).count();
            let trim_a = a[..run_a].trim_start_matches('0');
            let trim_b = b[..run_b].trim_start_matches('0');
            match trim_a
                .len()
                .cmp(&trim_b.len())
                .then_with(|| trim_a.cmp(trim_b))
            {
                Ordering::Equal => {
                    a = &a[run_a..];
                    b = &b[run_b..];
                    continue;
                }
                ord => return ord,
            }
        }
        let la = ca.to_lowercase().next().unwrap_or(ca);
        let lb = cb.to_lowercase().next().unwrap_or(cb);
        match la.cmp(&lb) {
            Ordering::Equal => {
                a = &a[ca.len_utf8()..];
                b = &b[cb.len_utf8()..];
            }
            ord => return ord,
        }
    }
    a.chars().count().cmp(&b.chars().count())
}

/// Sort entries in place. Folders always come first, regardless of key or
/// direction (matching Explorer's "folders on top" expectation).
pub fn sort_entries(entries: &mut [Entry], key: SortKey, ascending: bool) {
    // Unstable sort: names are unique within a folder, so ties are
    // fully broken by the name comparison; avoids the stable sort's
    // O(n/2) scratch allocation on huge folders.
    entries.sort_unstable_by(|a, b| {
        match (a.is_dir, b.is_dir) {
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        let ord = match key {
            SortKey::Name => natural_cmp(&a.name, &b.name),
            SortKey::Type => a
                .kind
                .label()
                .cmp(b.kind.label())
                .then_with(|| natural_cmp(&a.name, &b.name)),
            SortKey::Size => a
                .size
                .cmp(&b.size)
                .then_with(|| natural_cmp(&a.name, &b.name)),
            SortKey::Modified => a
                .modified_unix
                .cmp(&b.modified_unix)
                .then_with(|| natural_cmp(&a.name, &b.name)),
        };
        if ascending {
            ord
        } else {
            ord.reverse()
        }
    });
}

/// A standard location shown in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub label: String,
    pub path: PathBuf,
    pub icon: &'static str,
}

pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

/// Standard places: Home, Documents, Downloads, Pictures, Music, Videos,
/// Desktop, and the filesystem root / system drive. Only places that exist
/// are returned (root always does).
pub fn places() -> Vec<Place> {
    let mut out = Vec::new();
    if let Some(home) = home_dir() {
        out.push(Place {
            label: "Home".into(),
            path: home.clone(),
            icon: "home",
        });
        for (label, sub, icon) in [
            ("Desktop", "Desktop", "desktop"),
            ("Documents", "Documents", "documents"),
            ("Downloads", "Downloads", "downloads"),
            ("Pictures", "Pictures", "pictures"),
            ("Music", "Music", "music"),
            ("Videos", "Videos", "videos"),
        ] {
            let path = home.join(sub);
            if path.is_dir() {
                out.push(Place {
                    label: label.into(),
                    path,
                    icon,
                });
            }
        }
    }
    #[cfg(windows)]
    {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        out.push(Place {
            label: format!("Local Disk ({drive})"),
            path: PathBuf::from(format!("{drive}\\")),
            icon: "drive",
        });
    }
    #[cfg(not(windows))]
    {
        out.push(Place {
            label: "Computer (/)".into(),
            path: PathBuf::from("/"),
            icon: "drive",
        });
    }
    out
}

/// Recursive folder size in bytes. Symlinks are not followed (their own
/// size is counted), unreadable entries are skipped.
pub fn folder_size(path: &Path) -> u64 {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return 0,
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(read) = fs::read_dir(&dir) {
            for item in read.flatten() {
                if let Ok(m) = item.metadata() {
                    if m.is_dir() && !m.file_type().is_symlink() {
                        stack.push(item.path());
                    } else {
                        total = total.saturating_add(m.len());
                    }
                }
            }
        }
    }
    total
}

/// Count files and folders recursively: (files, folders).
pub fn folder_counts(path: &Path) -> (u64, u64) {
    let (mut files, mut folders) = (0u64, 0u64);
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(read) = fs::read_dir(&dir) {
            for item in read.flatten() {
                if let Ok(m) = item.metadata() {
                    if m.is_dir() && !m.file_type().is_symlink() {
                        folders += 1;
                        stack.push(item.path());
                    } else {
                        files += 1;
                    }
                }
            }
        }
    }
    (files, folders)
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Format Unix seconds as UTC `YYYY-MM-DD` without a date crate.
/// (Production UI layers local timezone/locale on top.)
pub fn format_date_utc(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    // Civil-from-days algorithm (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Unique temp directory, removed on drop.
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new(tag: &str) -> TempDir {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("crabby-core-test-{}-{tag}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            TempDir(path)
        }
        pub fn path(&self) -> &std::path::Path {
            &self.0
        }
        pub fn write(&self, rel: &str, contents: &[u8]) -> PathBuf {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&path, contents).unwrap();
            path
        }
        pub fn mkdir(&self, rel: &str) -> PathBuf {
            let path = self.0.join(rel);
            fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::TempDir;
    use super::*;

    #[test]
    fn lists_entries_with_metadata() {
        let dir = TempDir::new("list");
        dir.write("photo.png", b"12345");
        dir.write("notes.txt", b"hi");
        dir.mkdir("Subfolder");
        dir.write(".hidden", b"x");

        let listing = list_directory(dir.path()).unwrap();
        assert_eq!(listing.total_count(), 4);
        assert_eq!(listing.visible(false).len(), 3);
        assert_eq!(listing.parent.as_deref(), dir.path().parent());

        let photo = listing
            .entries
            .iter()
            .find(|e| e.name == "photo.png")
            .unwrap();
        assert_eq!(photo.size, 5);
        assert_eq!(photo.kind, Kind::Image);
        assert_eq!(photo.extension, "png");
        assert!(!photo.is_dir && !photo.is_hidden);
        assert!(photo.modified_unix > 0);

        let sub = listing
            .entries
            .iter()
            .find(|e| e.name == "Subfolder")
            .unwrap();
        assert!(sub.is_dir);
        assert_eq!(sub.kind, Kind::Folder);
        assert_eq!(sub.size_label(), "—");

        let hidden = listing
            .entries
            .iter()
            .find(|e| e.name == ".hidden")
            .unwrap();
        assert!(hidden.is_hidden);
    }

    #[test]
    fn list_missing_dir_errors() {
        assert!(list_directory(Path::new("/definitely/not/here/crabby")).is_err());
    }

    #[test]
    fn sorting_folders_first_and_natural_names() {
        let dir = TempDir::new("sort");
        for name in ["file10.txt", "file2.txt", "File1.txt", "aaa.zip"] {
            dir.write(name, b"x");
        }
        dir.mkdir("zzz-folder");
        dir.mkdir("aaa-folder");

        let mut listing = list_directory(dir.path()).unwrap();
        sort_entries(&mut listing.entries, SortKey::Name, true);
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "aaa-folder",
                "zzz-folder",
                "aaa.zip",
                "File1.txt",
                "file2.txt",
                "file10.txt"
            ]
        );

        sort_entries(&mut listing.entries, SortKey::Name, false);
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        // Folders still first even descending.
        assert_eq!(&names[..2], ["zzz-folder", "aaa-folder"]);
        assert_eq!(names[2], "file10.txt");
    }

    #[test]
    fn sorting_by_size_type_modified() {
        let dir = TempDir::new("sort2");
        dir.write("big.bin", &[0u8; 100]);
        dir.write("small.txt", b"x");
        dir.write("mid.png", &[0u8; 50]);
        let mut listing = list_directory(dir.path()).unwrap();

        sort_entries(&mut listing.entries, SortKey::Size, true);
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["small.txt", "mid.png", "big.bin"]);

        sort_entries(&mut listing.entries, SortKey::Type, true);
        let kinds: Vec<&str> = listing.entries.iter().map(|e| e.kind.label()).collect();
        assert_eq!(kinds, ["File", "Image", "Text"]); // alphabetical by label

        sort_entries(&mut listing.entries, SortKey::Modified, true);
        assert_eq!(listing.entries.len(), 3);
        assert_eq!(SortKey::from_str("date"), Some(SortKey::Modified));
        assert_eq!(SortKey::from_str("bogus"), None);
    }

    #[test]
    fn folder_size_and_counts_recursive() {
        let dir = TempDir::new("size");
        dir.write("a.txt", &[0u8; 10]);
        dir.write("sub/b.txt", &[0u8; 20]);
        dir.write("sub/deep/c.txt", &[0u8; 30]);
        assert_eq!(folder_size(dir.path()), 60);
        assert_eq!(folder_counts(dir.path()), (3, 2));
        assert_eq!(folder_size(&dir.path().join("a.txt")), 10);
        assert_eq!(folder_size(Path::new("/nope/crabby")), 0);
    }

    #[test]
    fn places_include_root_and_home() {
        let all = places();
        assert!(!all.is_empty());
        assert!(all.iter().any(|p| p.icon == "drive"));
        if home_dir().is_some() {
            assert!(all.iter().any(|p| p.label == "Home"));
        }
    }

    #[test]
    fn formatting_helpers() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_date_utc(0), "1970-01-01");
        assert_eq!(format_date_utc(1_700_000_000), "2023-11-14");
        assert_eq!(Kind::from_extension("JPG"), Kind::Image);
        assert_eq!(Kind::from_extension("unknownext"), Kind::Other);
    }
}

/// Format Unix seconds as `YYYY-MM-DD` (UTC). Civil-date conversion after
/// Howard Hinnant's algorithm; no date/time dependency.
pub fn format_date(unix_seconds: i64) -> String {
    if unix_seconds <= 0 {
        return "—".to_string();
    }
    let days = unix_seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}
