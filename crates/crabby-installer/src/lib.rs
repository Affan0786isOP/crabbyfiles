//! Crabby Installer: Calamares-style distro installer
//! prototype, live-persistence enable design, and the
//! first-boot wizard for Crabby Linux.
//!
//! * [`model`] — installer steps/validation/layout/dry-run job
//!   plan in the Calamares shape, implemented in pure Rust on
//!   the Crabby UI engine (not Calamares/Qt).
//! * [`persistence`] — the PERSISTENCE.md enable design as
//!   code: opt-in, home-only, LUKS by default, typed-device
//!   confirmation, conf checker twin of check-persistence.py.
//! * [`firstboot`] — once-per-home OOBE wizard model
//!   (appearance, defaults, privacy, updates).
//!
//! Safety contract: the distro installer is a dry-run
//! prototype — nothing in this crate opens, partitions,
//! formats or writes a disk, and its `execute_real` always
//! refuses. [`sandbox`] is the one execution-shaped path: it
//! writes inert layout metadata into a pre-sized regular
//! file only, refusing devices, symlinks, system/virtual
//! paths, mounted paths and digest mismatches. [`app_install`] is separate: a real app-install
//! execution engine (staged copy, rollback journal, uninstall
//! manifest) for installing the Crabby suite into a directory,
//! with registry/shortcut writes honestly plan-only. Pure
//! Rust, no new dependencies, no emojis (icons are drawn
//! vector shapes).

pub mod app_install;
pub mod configgen;
pub mod firstboot;
pub mod hardware;
pub mod installprobe;
pub mod manifest;
pub mod model;
pub mod persistence;
pub mod probe;
pub mod sandbox;
pub use crabby_suite_ui::png;

/// Cap for installer bookkeeping / probe text files, matching the
/// compat text-store cap: anything larger is not a file this crate
/// wrote, and loading it whole (or blocking on a fifo planted in
/// the install tree) must not happen before parsing.
pub(crate) const MAX_TEXT_FILE_BYTES: u64 = 1_048_576;

/// Read a text file with a hard size cap. The target must be a
/// regular file (a symlink to one is followed, as `etc/os-release`
/// commonly is; a fifo/device is refused instead of blocking).
/// Oversize is proven by reading cap+1 bytes, not by trusting
/// metadata.
pub(crate) fn read_bounded_text(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_TEXT_FILE_BYTES + 1).read_to_end(&mut buf))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if buf.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err(format!(
            "{} is larger than {MAX_TEXT_FILE_BYTES} bytes; refusing",
            path.display()
        ));
    }
    String::from_utf8(buf).map_err(|_| format!("{} is not valid UTF-8", path.display()))
}

pub use configgen::{build_config_bundle, BootloaderKind, ConfigBundle, LocaleProfile};
pub use firstboot::{FirstBootState, FirstBootStep, ThemeChoice, UpdateChannel};
pub use manifest::{
    build_manifest, evaluate_preflight, execute_real as execute_manifest_real, verify_rendered,
    InstallManifest, PreflightFacts, Refusal,
};
pub use model::{InstallPlan, InstallerState, Progress, Step};
pub use persistence::{Encryption, PersistencePlan};
pub use png::{encode_png_argb, encode_png_rgba};

#[cfg(test)]
mod bounded_read_tests {
    use super::read_bounded_text;

    #[test]
    fn bounded_text_refuses_oversized_and_non_regular() {
        let dir = std::env::temp_dir().join(format!("crabby-bounded-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.txt");
        std::fs::write(&small, "ok\n").unwrap();
        assert_eq!(read_bounded_text(&small).unwrap(), "ok\n");
        let big = dir.join("big.txt");
        std::fs::write(&big, vec![b'x'; (super::MAX_TEXT_FILE_BYTES + 1) as usize]).unwrap();
        assert!(read_bounded_text(&big).is_err());
        assert!(read_bounded_text(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
