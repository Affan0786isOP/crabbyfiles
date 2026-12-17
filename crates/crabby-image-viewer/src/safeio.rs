//! Bounded reads and atomic, symlink-refusing writes for files
//! the viewer touches in untrusted folders (photo sidecars) and
//! its own prefs/recents. A planted symlink at a sidecar path
//! must never be followed/truncated; oversized inputs are
//! refused whole, never partially applied or clobbered.

use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Image file cap, matching Archive's 512 MiB. This bounds
/// resident bytes only; decoder pixel caps (render/viewer)
/// are what stop small crafted headers.
pub const MAX_IMAGE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_LIBRARY_SIDECAR_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_EDIT_SIDECAR_BYTES: u64 = 64 * 1024;
pub const MAX_PREFS_BYTES: u64 = 64 * 1024;

fn too_large(what: &str, cap: u64) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{what} exceeds {cap}-byte cap"),
    )
}

/// Read at most `cap` bytes; refuse (named error) if the file
/// is larger. Uses metadata fast-path plus `take(cap+1)` so a
/// growing/special file cannot bypass the cap.
pub fn read_bounded(path: &Path, cap: u64, what: &str) -> io::Result<Vec<u8>> {
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.is_file() && meta.len() > cap {
            return Err(too_large(what, cap));
        }
    }
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    file.take(cap + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > cap {
        return Err(too_large(what, cap));
    }
    Ok(buf)
}

pub fn read_text_bounded(path: &Path, cap: u64, what: &str) -> io::Result<String> {
    let bytes = read_bounded(path, cap, what)?;
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Atomic private write: refuse a symlink at `path` (planted
/// in an untrusted photo folder), refuse to clobber an
/// existing file larger than `max_existing` (oversized/corrupt
/// originals are preserved), else temp `create_new` 0600 on
/// Unix in the same directory + fsync + rename + dir fsync.
/// Rename replaces the directory entry itself, never follows
/// a link.
pub fn write_atomic_private(
    path: &Path,
    contents: &[u8],
    max_existing: u64,
    what: &str,
) -> io::Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{what}: refusing to write through symlink {}",
                    path.display()
                ),
            ));
        }
        if meta.is_file() && meta.len() > max_existing {
            return Err(too_large(
                &format!("{what}: existing file not clobbered; it"),
                max_existing,
            ));
        }
    }
    let dir: PathBuf = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "crabby".into());
    let mut last_err = None;
    for _ in 0..16 {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{name}.tmp-{}-{n}", std::process::id()));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&tmp) {
            Ok(mut file) => {
                let result = (|| -> io::Result<()> {
                    file.write_all(contents)?;
                    file.sync_all()?;
                    drop(file);
                    std::fs::rename(&tmp, path)?;
                    #[cfg(unix)]
                    {
                        if let Ok(dir_file) = std::fs::File::open(&dir) {
                            let _ = dir_file.sync_all();
                        }
                    }
                    Ok(())
                })();
                if result.is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
                return result;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                last_err = Some(e);
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::AlreadyExists, "temp name clash")))
}

/// Sidecar write (`.crabbyedit` / `.crabby-library`): atomic,
/// symlink-refusing; an existing oversized sidecar (> library
/// cap) is not clobbered.
pub fn write_sidecar_atomic(path: &Path, text: &str) -> io::Result<()> {
    write_atomic_private(path, text.as_bytes(), MAX_LIBRARY_SIDECAR_BYTES, "sidecar")
}

/// Prefs/recents/settings write: same, with the 64 KiB
/// no-clobber bound matching the bounded load.
pub fn write_prefs_atomic(path: &Path, text: &str) -> io::Result<()> {
    write_atomic_private(path, text.as_bytes(), MAX_PREFS_BYTES, "prefs")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-safeio-{tag}-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn bounded_read_refuses_oversized() {
        let dir = temp_dir("read");
        let p = dir.join("big.bin");
        std::fs::write(&p, vec![7u8; 100]).unwrap();
        assert_eq!(read_bounded(&p, 100, "image").unwrap().len(), 100);
        let err = read_bounded(&p, 99, "image").unwrap_err();
        assert!(err.to_string().contains("exceeds 99-byte cap"), "{err}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn atomic_write_round_trip_and_no_clobber_oversized() {
        let dir = temp_dir("write");
        let p = dir.join("prefs.txt");
        write_prefs_atomic(&p, "a=1\n").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a=1\n");
        write_prefs_atomic(&p, "a=2\n").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a=2\n");
        // Oversized existing file is preserved, not clobbered.
        let big = vec![b'x'; (MAX_PREFS_BYTES + 1) as usize];
        std::fs::write(&p, &big).unwrap();
        assert!(write_prefs_atomic(&p, "a=3\n").is_err());
        assert_eq!(std::fs::read(&p).unwrap(), big);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let p2 = dir.join("mode.txt");
            write_prefs_atomic(&p2, "x").unwrap();
            let mode = std::fs::metadata(&p2).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn planted_symlink_target_unchanged() {
        let dir = temp_dir("link");
        let target = dir.join("victim.txt");
        std::fs::write(&target, "precious").unwrap();
        let sidecar = dir.join("photo.jpg.crabbyedit");
        std::os::unix::fs::symlink(&target, &sidecar).unwrap();
        let err = write_sidecar_atomic(&sidecar, "crabby-edit 1\n").unwrap_err();
        assert!(err.to_string().contains("symlink"), "{err}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "precious");
        // Library sidecar name likewise.
        let lib = dir.join(".crabby-library");
        std::os::unix::fs::symlink(&target, &lib).unwrap();
        assert!(write_sidecar_atomic(&lib, "x").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "precious");
        std::fs::remove_dir_all(&dir).ok();
    }
}
