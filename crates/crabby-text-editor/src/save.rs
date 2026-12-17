//! Atomic document writes shared by the GUI and the agent
//! facade: the one destructive-filesystem path in the editor,
//! so it lives in one audited place with its own tests.

use std::path::Path;

/// Write `bytes` to `path` atomically: a `create_new` temp
/// file in the same directory (never follows a planted
/// symlink), synced, then renamed over the destination, so a
/// crash or write failure leaves the previous file intact.
/// Existing permissions are carried over. A destination that
/// is itself a symlink is written through directly, preserving
/// the link the user set up (rename would replace it with a
/// regular file).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return std::fs::write(path, bytes);
    }
    // Rename would replace even a read-only file when the
    // directory is writable; a direct write would have been
    // refused, so keep that guard.
    if std::fs::metadata(path)
        .map(|m| m.permissions().readonly())
        .unwrap_or(false)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "file is read-only",
        ));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document".into());
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut last_err = None;
    for _ in 0..16 {
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = parent.join(format!(".{name}.crabby-tmp-{}-{n}", std::process::id()));
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(e);
                continue;
            }
            Err(e) => return Err(e),
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            if let Ok(meta) = std::fs::metadata(path) {
                let _ = std::fs::set_permissions(&tmp, meta.permissions());
            }
            drop(file);
            std::fs::rename(&tmp, path)
        })();
        match result {
            Ok(()) => {
                #[cfg(unix)]
                if let Ok(dir) = std::fs::File::open(parent) {
                    let _ = dir.sync_all();
                }
                return Ok(());
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::AlreadyExists, "temp file collision")
    }))
}


#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "crabby-editor-save-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn atomic_write_creates_and_overwrites_without_temp_leftovers() {
        let d = dir("basic");
        let f = d.join("a.txt");
        write_atomic(&f, b"one").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"one");
        write_atomic(&f, b"two-two").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two-two");
        let names: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.txt".to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_preserves_permissions_and_writes_through_symlink() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("perms");
        let f = d.join("a.txt");
        std::fs::write(&f, b"old").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&f, b"new").unwrap();
        let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
        // A symlinked destination keeps the link; the target is
        // updated instead of the link being replaced by a file.
        let target = d.join("target.txt");
        std::fs::write(&target, b"old").unwrap();
        let link = d.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write_atomic(&link, b"through").unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), b"through");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_refuses_readonly_and_missing_parent() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("refuse");
        let f = d.join("ro.txt");
        std::fs::write(&f, b"keep").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o444)).unwrap();
        assert!(write_atomic(&f, b"clobber").is_err());
        assert_eq!(std::fs::read(&f).unwrap(), b"keep");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let missing = d.join("nope").join("a.txt");
        assert!(write_atomic(&missing, b"x").is_err());
        assert!(!missing.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
