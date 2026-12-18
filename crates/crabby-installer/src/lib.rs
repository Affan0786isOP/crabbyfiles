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

pub use configgen::{build_config_bundle, BootloaderKind, ConfigBundle, LocaleProfile};
pub use firstboot::{FirstBootState, FirstBootStep, ThemeChoice, UpdateChannel};
pub use manifest::{
    build_manifest, evaluate_preflight, execute_real as execute_manifest_real, verify_rendered,
    InstallManifest, PreflightFacts, Refusal,
};
pub use model::{InstallPlan, InstallerState, Progress, Step};
pub use persistence::{Encryption, PersistencePlan};
pub use png::{encode_png_argb, encode_png_rgba};
