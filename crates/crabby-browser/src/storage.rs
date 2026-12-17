//! Web Storage (`localStorage`) with per-origin isolation,
//! a quota, and opt-in disk persistence under the profile
//! directory (`web-storage.txt`, atomic tmp+rename, corrupt
//! lines skipped). `sessionStorage` is separate and lives in
//! the JS runtime for one page load (see `js`).
//!
//! Origins are `scheme://host[:port]` for http/https and the
//! single `file://` origin for local files (mainstream
//! browsers partition file storage more strictly; the shared
//! file origin is the labeled simplification). Opaque origins
//! (`data:`, `crabby://`) get no persistent storage: the JS
//! layer falls back to a per-load in-memory map there.
//!
//! Nothing touches disk until [`open_web_storage`] is called
//! by the shell on a real run (never for `--render`/`--demo`),
//! matching the cookie/cache rule. Values are never exposed
//! through the agent API (counts only).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Per-origin quota in bytes (keys + values), matching the
/// ~5 MiB mainstream-browser convention.
pub const MAX_STORAGE_BYTES_PER_ORIGIN: usize = 5 * 1024 * 1024;
/// Total cap across origins, so many subdomains cannot fill
/// the disk 5 MiB at a time.
pub const MAX_STORAGE_BYTES_TOTAL: usize = 64 * 1024 * 1024;
/// Bound on the persisted file read at open.
const MAX_STORAGE_FILE_BYTES: u64 = 96 * 1024 * 1024;
pub const STORAGE_FILE: &str = "web-storage.txt";

#[derive(Default)]
struct Store {
    origins: BTreeMap<String, BTreeMap<String, String>>,
    dir: Option<PathBuf>,
}

fn store() -> &'static Mutex<Store> {
    static STORE: std::sync::OnceLock<Mutex<Store>> = std::sync::OnceLock::new();
    STORE.get_or_init(|| Mutex::new(Store::default()))
}

fn lock() -> std::sync::MutexGuard<'static, Store> {
    store().lock().unwrap_or_else(|e| e.into_inner())
}

/// Storage origin for a document URL, or None for opaque
/// origins that must not persist.
pub fn origin_for_url(url: &str) -> Option<String> {
    let parsed = crate::url::parse_absolute(url)?;
    match parsed.scheme.as_str() {
        "http" | "https" => {
            let default_port = if parsed.scheme == "https" { 443 } else { 80 };
            match parsed.port {
                Some(port) if port != default_port => {
                    Some(format!("{}://{}:{}", parsed.scheme, parsed.host, port))
                }
                _ => Some(format!("{}://{}", parsed.scheme, parsed.host)),
            }
        }
        "file" => Some("file://".to_string()),
        _ => None,
    }
}

/// Open persistent storage under `dir`, loading any existing
/// `web-storage.txt`. Replaces the in-memory state.
pub fn open_web_storage(dir: &Path) -> std::io::Result<()> {
    let mut loaded = Store {
        origins: BTreeMap::new(),
        dir: Some(dir.to_path_buf()),
    };
    let read = (|| -> std::io::Result<String> {
        use std::io::Read;
        let file = std::fs::File::open(dir.join(STORAGE_FILE))?;
        let mut buf = Vec::new();
        file.take(MAX_STORAGE_FILE_BYTES + 1)
            .read_to_end(&mut buf)?;
        if buf.len() as u64 > MAX_STORAGE_FILE_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "web-storage.txt exceeds the storage size bound",
            ));
        }
        String::from_utf8(buf).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    })();
    match read {
        Ok(text) => {
            // Enforce the same quotas on load as on set: a
            // corrupt or hostile file cannot exceed them.
            let mut total = 0usize;
            for line in text.lines() {
                let fields: Vec<&str> = line.split('\t').collect();
                if fields.len() == 3 {
                    let origin = unescape(fields[0]);
                    let key = unescape(fields[1]);
                    let value = unescape(fields[2]);
                    if origin.is_empty() {
                        continue;
                    }
                    let entry_bytes = key.len() + value.len();
                    if loaded.origin_bytes(&origin) + entry_bytes > MAX_STORAGE_BYTES_PER_ORIGIN
                        || total + entry_bytes > MAX_STORAGE_BYTES_TOTAL
                    {
                        continue;
                    }
                    total += entry_bytes;
                    loaded.origins.entry(origin).or_default().insert(key, value);
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    *lock() = loaded;
    Ok(())
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

impl Store {
    fn save(&self) {
        let Some(dir) = &self.dir else { return };
        let mut text = String::new();
        for (origin, entries) in &self.origins {
            for (key, value) in entries {
                text.push_str(&format!(
                    "{}\t{}\t{}\n",
                    escape(origin),
                    escape(key),
                    escape(value)
                ));
            }
        }
        let tmp = dir.join("web-storage.txt.tmp");
        let target = dir.join(STORAGE_FILE);
        let write = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            // Storage can hold site tokens: owner-only on Unix,
            // and never write through a planted tmp symlink.
            let _ = std::fs::remove_file(&tmp);
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &target)
        })();
        if write.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    fn origin_bytes(&self, origin: &str) -> usize {
        self.origins
            .get(origin)
            .map(|entries| entries.iter().map(|(k, v)| k.len() + v.len()).sum())
            .unwrap_or(0)
    }
}

pub fn storage_get(origin: &str, key: &str) -> Option<String> {
    lock()
        .origins
        .get(origin)
        .and_then(|entries| entries.get(key).cloned())
}

/// Set one entry. Err is the quota message the JS layer
/// surfaces as a `QuotaExceededError`.
pub fn storage_set(origin: &str, key: &str, value: &str) -> Result<(), String> {
    let mut store = lock();
    let replaced = store
        .origins
        .get(origin)
        .and_then(|entries| entries.get(key))
        .map(|old| key.len() + old.len())
        .unwrap_or(0);
    let projected = store.origin_bytes(origin) - replaced + key.len() + value.len();
    if projected > MAX_STORAGE_BYTES_PER_ORIGIN {
        return Err(format!(
            "localStorage quota exceeded for {origin} (5 MiB per origin)"
        ));
    }
    let total: usize = store
        .origins
        .values()
        .flat_map(|entries| entries.iter())
        .map(|(k, v)| k.len() + v.len())
        .sum();
    if total - replaced + key.len() + value.len() > MAX_STORAGE_BYTES_TOTAL {
        return Err("localStorage total quota exceeded (64 MiB)".to_string());
    }
    store
        .origins
        .entry(origin.to_string())
        .or_default()
        .insert(key.to_string(), value.to_string());
    store.save();
    Ok(())
}

pub fn storage_remove(origin: &str, key: &str) {
    let mut store = lock();
    if let Some(entries) = store.origins.get_mut(origin) {
        entries.remove(key);
        if entries.is_empty() {
            store.origins.remove(origin);
        }
        store.save();
    }
}

pub fn storage_clear_origin(origin: &str) {
    let mut store = lock();
    if store.origins.remove(origin).is_some() {
        store.save();
    }
}

pub fn storage_keys(origin: &str) -> Vec<String> {
    lock()
        .origins
        .get(origin)
        .map(|entries| entries.keys().cloned().collect())
        .unwrap_or_default()
}

/// (origin count, entry count) for settings/clear-data/agent
/// counts. Values are never returned here.
pub fn storage_counts() -> (usize, usize) {
    let store = lock();
    (
        store.origins.len(),
        store.origins.values().map(|e| e.len()).sum(),
    )
}

/// Remove all origins. Returns entries removed.
pub fn clear_web_storage() -> usize {
    let mut store = lock();
    let removed: usize = store.origins.values().map(|e| e.len()).sum();
    store.origins.clear();
    store.save();
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_partition_by_scheme_host_port() {
        assert_eq!(
            origin_for_url("https://example.com/a?b=1").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            origin_for_url("https://example.com:443/a").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            origin_for_url("http://example.com:8080/a").as_deref(),
            Some("http://example.com:8080")
        );
        assert_eq!(
            origin_for_url("file:///home/user/page.html").as_deref(),
            Some("file://")
        );
        assert_eq!(origin_for_url("data:text/html,hi"), None);
        assert_eq!(origin_for_url("crabby://start"), None);
    }

    #[test]
    fn set_get_remove_clear_and_quota() {
        let origin = "https://storage-test.example";
        storage_clear_origin(origin);
        storage_set(origin, "k\t1", "v\n1").unwrap();
        assert_eq!(storage_get(origin, "k\t1").as_deref(), Some("v\n1"));
        assert_eq!(storage_keys(origin), vec!["k\t1".to_string()]);
        // Other origin cannot see it.
        assert_eq!(storage_get("https://other.example", "k\t1"), None);
        let huge = "x".repeat(MAX_STORAGE_BYTES_PER_ORIGIN);
        assert!(storage_set(origin, "huge", &huge).is_err());
        storage_remove(origin, "k\t1");
        assert_eq!(storage_get(origin, "k\t1"), None);
        storage_set(origin, "a", "1").unwrap();
        storage_clear_origin(origin);
        assert!(storage_keys(origin).is_empty());
    }
}
