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
    let os_release = crate::read_bounded_text(&canon.join("etc/os-release"))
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
    if let Ok(m) = fs::symlink_metadata(&marker) {
        if m.file_type().is_symlink() || !m.is_file() {
            return Err("marker-not-a-regular-file".into());
        }
    }
    fs::write(&marker, format!("{token}\n")).map_err(|e| format!("write-marker:{e}"))?;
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
}
