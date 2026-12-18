//! Shared helpers for the crate's tab-separated text stores:
//! escaping, and the symlinked-parent guard their atomic saves share.
//! (failure learning, prefix registry, profiles, VM images).
//! Fields may contain spaces and paths, never raw tabs/newlines.

pub(crate) fn esc(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    for ch in field.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn unesc(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// `Some(true)`/`Some(false)`/`None` as `1`/`0`/`-` for tri-state
/// profile fields (unset means "inherit", which must round-trip
/// distinctly from an explicit off).
pub(crate) fn tri(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "1",
        Some(false) => "0",
        None => "-",
    }
}

pub(crate) fn parse_tri(s: &str) -> Option<Option<bool>> {
    match s {
        "1" => Some(Some(true)),
        "0" => Some(Some(false)),
        "-" => Some(None),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_round_trips() {
        for s in [
            "plain",
            "a\tb",
            "back\\slash",
            "line\nbreak",
            "C:\\Games\\x.exe",
        ] {
            assert_eq!(unesc(&esc(s)), s);
        }
        assert_eq!(parse_tri(tri(Some(true))), Some(Some(true)));
        assert_eq!(parse_tri(tri(None)), Some(None));
        assert_eq!(parse_tri("?"), None);
    }
}

/// Refuse a store path whose existing parent components include a
/// symlink or a non-directory. The atomic temp+rename saves refuse
/// a symlinked target file, but a symlinked parent directory would
/// still redirect the temp file and the rename into the link
/// target, clobbering a same-named file there. Components that do
/// not exist yet are left to the save itself (it creates nothing,
/// so the temp open fails honestly). The macOS canonical system
/// links (`/tmp`, `/var`, `/etc` -> `/private/...`) are exempt at
/// exactly those spelled paths, matching the recovery prefs guard;
/// anything below them is still checked.
pub(crate) fn refuse_symlinked_store_parent(
    path: &std::path::Path,
    what: &str,
) -> std::io::Result<()> {
    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(());
    };
    let mut cur = std::path::PathBuf::new();
    for comp in parent.components() {
        cur.push(comp.as_os_str());
        if matches!(cur.to_str(), Some("/tmp" | "/var" | "/etc")) {
            continue;
        }
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "refusing to write {what} through symlinked parent {}",
                        cur.display()
                    ),
                ));
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "refusing to write {what}: parent {} is not a directory",
                        cur.display()
                    ),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod parent_guard_tests {
    use super::refuse_symlinked_store_parent;
    use std::path::PathBuf;

    fn fixture(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-compat-parent-guard-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn plain_and_missing_parents_pass() {
        let dir = fixture("plain");
        assert!(refuse_symlinked_store_parent(&dir.join("store.txt"), "store").is_ok());
        assert!(
            refuse_symlinked_store_parent(&dir.join("nope/store.txt"), "store").is_ok(),
            "missing parent is the save's own honest failure, not a guard refusal"
        );
        assert!(refuse_symlinked_store_parent(std::path::Path::new("store.txt"), "store").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_parent_component_is_refused() {
        let dir = fixture("link");
        let real = dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, dir.join("link")).unwrap();
        let err = refuse_symlinked_store_parent(&dir.join("link/store.txt"), "store")
            .expect_err("symlinked parent must refuse");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        // Nested below a plain dir is refused too.
        std::fs::create_dir_all(dir.join("plain")).unwrap();
        std::os::unix::fs::symlink(&real, dir.join("plain/link")).unwrap();
        assert!(refuse_symlinked_store_parent(&dir.join("plain/link/store.txt"), "store").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_directory_parent_is_refused() {
        let dir = fixture("file");
        std::fs::write(dir.join("afile"), "x").unwrap();
        assert!(refuse_symlinked_store_parent(&dir.join("afile/store.txt"), "store").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
