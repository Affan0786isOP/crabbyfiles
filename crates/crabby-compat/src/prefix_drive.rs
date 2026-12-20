//! Managed-prefix drive bridge core: resolve a registry id to the
//! on-disk prefix directory that drive-mapping operations may act
//! on, and render that prefix's drive mappings for display.
//!
//! Resolution is deliberately strict. A registered path that has
//! been replaced by a symlink is refused outright — the link is
//! never followed and its target is never touched — because drive
//! add/remove unlinks and creates entries under `dosdevices/`, and
//! following a swapped-in link would mutate some other directory.
//! A missing path is an orphaned registry entry, not something to
//! recreate silently.

use crate::prefix::{PrefixInspection, PrefixRegistry};
use crate::textfmt::esc_display;
use std::path::PathBuf;

/// A registry entry resolved to a verified on-disk directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedDriveTarget {
    pub id: String,
    pub path: PathBuf,
}

/// Resolve `id` in `registry` to its prefix directory.
///
/// Refuses (without following or touching anything) when the id is
/// unknown, the registered path is a symlink, the path is missing
/// (orphaned entry), or the path exists but is not a directory.
pub fn resolve_managed_prefix(
    registry: &PrefixRegistry,
    id: &str,
) -> Result<ManagedDriveTarget, String> {
    let entry = registry.get(id).ok_or_else(|| {
        format!(
            "unknown prefix id {:?}: run `prefix registry list` to see registered prefixes",
            esc_display(id)
        )
    })?;
    // symlink_metadata, never metadata: a symlinked registered
    // path must be seen as a link and refused, not followed into
    // whatever directory it now points at.
    let meta = match entry.path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "prefix {:?} is registered at {} but that path is missing: \
                 run `prefix registry orphans` to review orphaned entries, or \
                 `prefix registry remove` to unregister it",
                esc_display(id),
                esc_display(&entry.path.to_string_lossy())
            ));
        }
        Err(e) => {
            return Err(format!(
                "cannot inspect registered path {} for prefix {:?}: {}",
                esc_display(&entry.path.to_string_lossy()),
                esc_display(id),
                esc_display(&e.to_string())
            ));
        }
    };
    if meta.file_type().is_symlink() {
        return Err(format!(
            "refusing prefix {:?}: registered path {} is a symlink; \
             the link target was not followed or touched",
            esc_display(id),
            esc_display(&entry.path.to_string_lossy())
        ));
    }
    if !meta.is_dir() {
        return Err(format!(
            "prefix {:?} is registered at {} but that path is not a directory",
            esc_display(id),
            esc_display(&entry.path.to_string_lossy())
        ));
    }
    Ok(ManagedDriveTarget {
        id: entry.id.clone(),
        path: entry.path.clone(),
    })
}

/// Render a managed prefix's drive mappings, one fact per line,
/// each line newline-terminated.
pub fn render_managed_drive_list(
    target: &ManagedDriveTarget,
    inspection: &PrefixInspection,
) -> String {
    let mut out = String::new();
    // Stored/observed strings are esc_display-escaped so a
    // newline/ESC/bidi control in an id, path, target, or warning
    // cannot forge extra lines.
    out.push_str(&format!(
        "prefix: {} ({})\n",
        esc_display(&target.id),
        esc_display(&target.path.to_string_lossy())
    ));
    out.push_str(&format!(
        "health: {}\n",
        esc_display(&inspection.health.label())
    ));
    for mapping in &inspection.drive_mappings {
        out.push_str(&format!(
            "drive {}: -> {}{}\n",
            mapping.letter,
            esc_display(&mapping.target.to_string_lossy()),
            if mapping.target_exists {
                ""
            } else {
                " (missing)"
            }
        ));
    }
    out.push_str(&format!(
        "{} drive mapping(s)\n",
        inspection.drive_mappings.len()
    ));
    for warning in &inspection.warnings {
        out.push_str(&format!("warning: {}\n", esc_display(warning)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefix::{DriveMapping, ManagedPrefix, PrefixArch, PrefixHealth, PrefixKind};
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "crabby-prefix-drive-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn registry_with(id: &str, path: &Path) -> PrefixRegistry {
        let mut registry = PrefixRegistry::new();
        registry
            .add(ManagedPrefix {
                id: id.to_string(),
                name: id.to_string(),
                path: path.to_path_buf(),
                kind: PrefixKind::Wine,
                arch: PrefixArch::Win64,
                runtime_id: None,
                created_unix: 0,
                last_used_unix: None,
            })
            .expect("register fixture prefix");
        registry
    }

    #[test]
    fn resolve_ok_returns_id_and_path() {
        let dir = temp_dir("ok");
        let registry = registry_with("starfall", &dir);
        let target = resolve_managed_prefix(&registry, "starfall").expect("resolves");
        assert_eq!(target.id, "starfall");
        assert_eq!(target.path, dir);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn resolve_unknown_id_names_id_and_remedy() {
        let registry = PrefixRegistry::new();
        let err = resolve_managed_prefix(&registry, "nope").expect_err("unknown id refused");
        assert!(err.contains("nope"), "error names the id: {err}");
        assert!(
            err.contains("prefix registry list"),
            "error names the remedy: {err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_symlinked_path_refused_and_victim_intact() {
        let base = temp_dir("symlink");
        let victim = base.join("victim");
        std::fs::create_dir_all(&victim).expect("create victim dir");
        let sentinel = victim.join("keep.txt");
        std::fs::write(&sentinel, "untouched").expect("write sentinel");
        let link = base.join("registered");
        std::os::unix::fs::symlink(&victim, &link).expect("create symlink");

        let registry = registry_with("starfall", &link);
        let err = resolve_managed_prefix(&registry, "starfall").expect_err("symlink refused");
        assert!(err.contains("symlink"), "error says symlink: {err}");
        // The link itself and everything behind it are untouched.
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(
            std::fs::read_to_string(&sentinel).expect("sentinel still readable"),
            "untouched"
        );
        std::fs::remove_dir_all(&base).expect("cleanup");
    }

    #[test]
    fn resolve_missing_path_names_orphan_remedy() {
        let base = temp_dir("missing");
        let gone = base.join("gone");
        let registry = registry_with("starfall", &gone);
        let err = resolve_managed_prefix(&registry, "starfall").expect_err("missing refused");
        assert!(
            err.contains("prefix registry orphans"),
            "error names orphan review: {err}"
        );
        assert!(
            err.contains("prefix registry remove"),
            "error names unregister remedy: {err}"
        );
        std::fs::remove_dir_all(&base).expect("cleanup");
    }

    #[test]
    fn resolve_non_directory_refused() {
        let base = temp_dir("nondir");
        let file = base.join("a-file");
        std::fs::write(&file, "not a prefix").expect("write file");
        let registry = registry_with("starfall", &file);
        let err = resolve_managed_prefix(&registry, "starfall").expect_err("non-dir refused");
        assert!(
            err.contains("not a directory"),
            "error says not a directory: {err}"
        );
        std::fs::remove_dir_all(&base).expect("cleanup");
    }

    #[test]
    fn render_lists_mappings_missing_and_warnings() {
        let target = ManagedDriveTarget {
            id: "starfall".to_string(),
            path: PathBuf::from("/prefixes/starfall"),
        };
        let inspection = PrefixInspection {
            path: PathBuf::from("/prefixes/starfall"),
            kind: Some(PrefixKind::Wine),
            health: PrefixHealth::Initialized,
            arch: Some(PrefixArch::Win64),
            windows_version: None,
            proton_version: None,
            drive_mappings: vec![
                DriveMapping {
                    letter: 'c',
                    target: PathBuf::from("../drive_c"),
                    target_exists: true,
                },
                DriveMapping {
                    letter: 'd',
                    target: PathBuf::from("/gone/games"),
                    target_exists: false,
                },
            ],
            size_bytes: 0,
            size_truncated: false,
            warnings: vec!["dosdevices/z: points at /".to_string()],
        };
        let rendered = render_managed_drive_list(&target, &inspection);
        assert_eq!(
            rendered,
            "prefix: starfall (/prefixes/starfall)\n\
             health: initialized\n\
             drive c: -> ../drive_c\n\
             drive d: -> /gone/games (missing)\n\
             2 drive mapping(s)\n\
             warning: dosdevices/z: points at /\n"
        );
    }

    #[test]
    fn render_escapes_stored_text() {
        let evil = "evil\nwarning: forged\u{1b}[2K\u{202e}\u{2029}drive z: -> /";
        let target = ManagedDriveTarget {
            id: evil.to_string(),
            path: PathBuf::from(format!("/tmp/{evil}")),
        };
        let inspection = PrefixInspection {
            path: target.path.clone(),
            kind: Some(PrefixKind::Wine),
            health: PrefixHealth::Initialized,
            arch: None,
            windows_version: None,
            proton_version: None,
            drive_mappings: vec![DriveMapping {
                letter: 'd',
                target: PathBuf::from(format!("/tmp/{evil}")),
                target_exists: false,
            }],
            size_bytes: 0,
            size_truncated: false,
            warnings: vec![evil.to_string()],
        };
        let rendered = render_managed_drive_list(&target, &inspection);
        assert!(!rendered.contains('\u{1b}'), "{rendered:?}");
        assert!(!rendered.contains('\u{202e}'), "{rendered:?}");
        assert!(!rendered.contains('\u{2029}'), "{rendered:?}");
        assert!(
            !rendered.lines().any(|line| line == "warning: forged"),
            "forged warning line: {rendered:?}"
        );
        assert!(rendered.contains("\\u{202e}"), "{rendered:?}");
        assert!(rendered.contains("1 drive mapping(s)\n"), "{rendered:?}");
    }
}
