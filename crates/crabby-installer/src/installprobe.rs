//! Guest install-probe token marker writer (Leap 6).
//!
//! The guest half lives in `crabby-boot-smoke`
//! (`crabby.installprobe=verify`): after an install-to-disk
//! run, the guest verifies it booted the installed system and
//! that `/var/lib/crabby/install-probe-token` contains the
//! harness token. This module is the writer side: it places
//! that marker into a mounted target root, fail-closed.
//!
//! Refusals (nothing is written): bad token charset, target
//! root missing/not a directory/symlink, target root is the
//! running root `/`, no `etc/os-release` with `ID=crabby`
//! (not an installed Crabby root), or any symlink component
//! in `var/lib/crabby` inside the target (traversal guard).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const MARKER_REL: &str = "var/lib/crabby/install-probe-token";

pub fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Write the probe token marker into `target_root`.
/// Returns the marker path on success.
pub fn write_install_probe_token(target_root: &Path, token: &str) -> Result<PathBuf, String> {
    if !valid_token(token) {
        return Err("bad-token".into());
    }
    let meta = fs::symlink_metadata(target_root).map_err(|_| "target-root-missing".to_string())?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("target-root-not-a-real-directory".into());
    }
    let canon = target_root
        .canonicalize()
        .map_err(|_| "target-root-missing".to_string())?;
    if canon == Path::new("/") {
        return Err("target-root-is-running-root".into());
    }
    // The os-release identity must come from inside the
    // target root: an absolute symlink (or symlinked etc/)
    // to a host file claiming ID=crabby must not validate a
    // foreign root. A relative link staying inside the root
    // (Debian-style ../usr/lib/os-release) still resolves
    // contained and is accepted.
    let os_release_path = canon
        .join("etc/os-release")
        .canonicalize()
        .map_err(|_| "target-root-no-os-release".to_string())?;
    if !os_release_path.starts_with(&canon) {
        return Err("target-root-not-crabby".into());
    }
    let os_release = crate::read_bounded_text(&os_release_path)
        .map_err(|_| "target-root-no-os-release".to_string())?;
    if !os_release.lines().any(|l| l.trim() == "ID=crabby") {
        return Err("target-root-not-crabby".into());
    }
    // No symlink components below the target root.
    let mut dir = canon.clone();
    for part in ["var", "lib", "crabby"] {
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(format!("symlink-component:{}", dir.display()));
            }
            Ok(m) if !m.is_dir() => {
                return Err(format!("not-a-directory:{}", dir.display()));
            }
            Ok(_) => {}
            Err(_) => {
                fs::create_dir(&dir).map_err(|e| format!("mkdir:{}:{e}", dir.display()))?;
            }
        }
    }
    let marker = canon.join(MARKER_REL);
    // O_NOFOLLOW|O_NONBLOCK create-or-truncate with an fstat
    // regular-file check: a marker swapped for a symlink or
    // fifo after any stat check refuses instead of being
    // followed/blocked on.
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(0o400000 | 0o4000); // O_NOFOLLOW | O_NONBLOCK (Linux)
    }
    let mut file = opts
        .open(&marker)
        .map_err(|_| "marker-not-a-regular-file".to_string())?;
    if !file.metadata().map(|m| m.is_file()).unwrap_or(false) {
        return Err("marker-not-a-regular-file".into());
    }
    file.write_all(format!("{token}\n").as_bytes())
        .map_err(|e| format!("write-marker:{e}"))?;
    Ok(marker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn fixture_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-installprobe-{}-{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("etc")).unwrap();
        fs::write(dir.join("etc/os-release"), "ID=crabby\n").unwrap();
        dir
    }

    #[test]
    fn writes_marker_into_installed_root() {
        let root = fixture_root("ok");
        let marker = write_install_probe_token(&root, "tok-9").unwrap();
        assert_eq!(fs::read_to_string(marker).unwrap(), "tok-9\n");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_bad_tokens_and_writes_nothing() {
        let root = fixture_root("badtoken");
        for bad in ["", "has space", "a/b", "../x", "tok;rm"] {
            assert_eq!(
                write_install_probe_token(&root, bad).unwrap_err(),
                "bad-token"
            );
        }
        assert!(!root.join(MARKER_REL).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_non_crabby_and_missing_roots() {
        let root = fixture_root("notcrabby");
        fs::write(root.join("etc/os-release"), "ID=debian\n").unwrap();
        assert_eq!(
            write_install_probe_token(&root, "tok-1").unwrap_err(),
            "target-root-not-crabby"
        );
        assert_eq!(
            write_install_probe_token(Path::new("/nonexistent-crabby-root"), "tok-1").unwrap_err(),
            "target-root-missing"
        );
        assert_eq!(
            write_install_probe_token(Path::new("/"), "tok-1").unwrap_err(),
            "target-root-is-running-root"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_symlink_root_and_components() {
        let root = fixture_root("symlink");
        let link = root.with_extension("link");
        let _ = fs::remove_file(&link);
        symlink(&root, &link).unwrap();
        assert_eq!(
            write_install_probe_token(&link, "tok-1").unwrap_err(),
            "target-root-not-a-real-directory"
        );
        fs::create_dir_all(root.join("var/lib")).unwrap();
        symlink("/tmp", root.join("var/lib/crabby")).unwrap();
        assert!(write_install_probe_token(&root, "tok-1")
            .unwrap_err()
            .starts_with("symlink-component:"));
        assert!(!Path::new("/tmp/install-probe-token").exists());
        let _ = fs::remove_file(link);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_external_os_release_symlink_and_marker_symlink() {
        // Host file claiming ID=crabby outside the root must
        // not validate a foreign target root.
        let root = fixture_root("extlink");
        let outside = root.with_extension("host-os-release");
        fs::write(&outside, "ID=crabby\n").unwrap();
        fs::remove_file(root.join("etc/os-release")).unwrap();
        symlink(&outside, root.join("etc/os-release")).unwrap();
        assert_eq!(
            write_install_probe_token(&root, "tok-1").unwrap_err(),
            "target-root-not-crabby"
        );
        assert!(!root.join(MARKER_REL).exists());
        // Relative link staying inside the root is fine.
        fs::create_dir_all(root.join("usr/lib")).unwrap();
        fs::write(root.join("usr/lib/os-release"), "ID=crabby\n").unwrap();
        fs::remove_file(root.join("etc/os-release")).unwrap();
        symlink("../usr/lib/os-release", root.join("etc/os-release")).unwrap();
        let marker = write_install_probe_token(&root, "tok-2").unwrap();
        // Marker swapped for a symlink refuses, target untouched.
        fs::remove_file(&marker).unwrap();
        symlink(&outside, &marker).unwrap();
        assert_eq!(
            write_install_probe_token(&root, "tok-3").unwrap_err(),
            "marker-not-a-regular-file"
        );
        assert_eq!(fs::read_to_string(&outside).unwrap(), "ID=crabby\n");
        let _ = fs::remove_file(outside);
        let _ = fs::remove_dir_all(root);
    }
}
