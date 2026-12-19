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
//! * [`a11y`] — per-step accessibility model (roles, labels,
//!   focus order, live-region announcements) over demo and
//!   probed state, dumped by `--a11y-tree`.
//! * [`focus`] — pure keyboard focus model over the same
//!   action ids the GUI registers as click regions (Tab /
//!   Shift+Tab / arrows / Enter / Space, disabled skipping,
//!   label-only announcements; no AT bridge claimed).
//! * [`install_journal`] — crash-recovery journal bound to a
//!   sealed manifest (strict canonical text, guarded atomic
//!   save, per-job phases) plus the recovery classifier that
//!   decides not-started / resume / completed / manual /
//!   identity-mismatch without ever guessing past an
//!   interrupted destructive or unknown job.
//! * [`shadow_crypt`] — SHA-512-crypt (`$6$`) shadow
//!   password hashing for the helper: the fd-transported
//!   user password becomes a glibc/libxcrypt-verifiable
//!   shadow field (fresh random salt, explicit rounds),
//!   replacing the sealed plan's password-pending marker.
//! * [`journal_placement`] — canonical install-journal
//!   placement: explicit/env/canonical discovery with no
//!   silent fallback, symlinked-parent refusal, 0700 parent
//!   preparation, and the live-tmpfs persistence warning.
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

pub mod a11y;
pub mod app_install;
pub mod configgen;
pub mod firstboot;
pub mod focus;
pub mod hardware;
pub mod helper;
pub mod helper_client;
pub mod helper_exec;
pub mod install_journal;
pub mod installprobe;
pub mod journal_placement;
pub mod manifest;
pub mod model;
pub mod persistence;
pub mod probe;
pub mod recovery_surface;
pub mod sandbox;
pub mod shadow_crypt;
pub mod wizard_run;
pub use crabby_suite_ui::png;

/// Cap for installer bookkeeping / probe text files, matching the
/// compat text-store cap: anything larger is not a file this crate
/// wrote, and loading it whole (or blocking on a fifo planted in
/// the install tree) must not happen before parsing.
pub(crate) const MAX_TEXT_FILE_BYTES: u64 = 1_048_576;

/// Open `path` for reading only if the opened object is a
/// regular file. The open itself is O_NONBLOCK on Unix: a fifo
/// (planted directly, or swapped in after a caller's stat)
/// would otherwise block `open` forever before any metadata
/// check could refuse it. Symlinks to a regular file are
/// followed. O_NONBLOCK is a no-op for regular files.
pub(crate) fn open_regular_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    open_regular_file_inner(path, false)
}

/// Like [`open_regular_file`] but a symlink at `path` itself
/// is refused (O_NOFOLLOW) instead of followed, in the same
/// open that fstat-checks regularity — no stat-then-open
/// window for a swapped symlink/fifo. For caller-named
/// request/manifest files, where following a planted link
/// would read a different file than the one named.
pub fn open_nofollow_regular_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    open_regular_file_inner(path, true)
}

fn open_regular_file_inner(
    path: &std::path::Path,
    nofollow: bool,
) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "linux")]
        const O_NONBLOCK: i32 = 0o4000;
        #[cfg(target_os = "linux")]
        const O_NOFOLLOW: i32 = 0o400000;
        #[cfg(not(target_os = "linux"))]
        const O_NONBLOCK: i32 = 0x0004;
        #[cfg(not(target_os = "linux"))]
        const O_NOFOLLOW: i32 = 0x0100;
        opts.custom_flags(O_NONBLOCK | if nofollow { O_NOFOLLOW } else { 0 });
    }
    #[cfg(not(unix))]
    let _ = nofollow;
    let file = opts.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        ));
    }
    Ok(file)
}

/// Read a text file with a hard size cap. The target must be a
/// regular file (a symlink to one is followed, as `etc/os-release`
/// commonly is; a fifo/device is refused instead of blocking).
/// Oversize is proven by reading cap+1 bytes, not by trusting
/// metadata.
pub(crate) fn read_bounded_text(path: &std::path::Path) -> Result<String, String> {
    read_bounded_text_capped(path, MAX_TEXT_FILE_BYTES)
}

/// [`read_bounded_text`] with a caller-chosen cap, for sysfs/proc
/// attribute files that are a few bytes on a real system: a
/// planted fifo/huge attr under a probe root must refuse (the
/// caller's existing unreadable-attr fallback), never hang the
/// wizard probe or load whole.
pub(crate) fn read_bounded_text_capped(path: &std::path::Path, cap: u64) -> Result<String, String> {
    use std::io::Read;
    let mut buf = Vec::new();
    open_regular_file(path)
        .and_then(|f| f.take(cap.saturating_add(1)).read_to_end(&mut buf))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if buf.len() as u64 > cap {
        return Err(format!(
            "{} is larger than {cap} bytes; refusing",
            path.display()
        ));
    }
    String::from_utf8(buf).map_err(|_| format!("{} is not valid UTF-8", path.display()))
}

/// Directory entries capped during iteration, for probe roots
/// (`/sys/block`, `/sys/bus/pci/devices`, `/dev/disk/by-*`, ...):
/// a planted huge listing must not stall the probe or exhaust
/// memory before the caller truncates. Real probe roots hold at
/// most a few hundred entries.
pub(crate) fn capped_dir_entries(path: &std::path::Path, cap: usize) -> Vec<std::fs::DirEntry> {
    match std::fs::read_dir(path) {
        Ok(rd) => rd.flatten().take(cap).collect(),
        Err(_) => Vec::new(),
    }
}

/// Read a kernel-generated text file (`/proc/...`, `/sys/...`)
/// with a hard cap, decoding lossily. The opened object must
/// be a regular file (proc/sys text entries are, size 0
/// notwithstanding; a symlink to one, as `/proc/mounts` is,
/// is followed): a fifo planted at the path must refuse via
/// the non-blocking open + fstat check, never block the open
/// or read as an empty (fail-open) table. Lossy decoding
/// matters for safety: a non-UTF-8 mountpoint or device name in
/// `/proc/mounts` must not fail the whole read and leave callers
/// with an empty mount table (which would silently bypass the
/// mounted-disk and mounted-path refusals). Oversize is an
/// error, never a silent truncation: a mount table cut at the
/// cap could hide the very mount a refusal depends on, so
/// callers must fail closed on `Err` (cap+1 bytes are read to
/// prove the file fits, so memory stays bounded).
pub fn read_kernel_text(path: &std::path::Path, cap: u64) -> std::io::Result<String> {
    use std::io::Read;
    if cap == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "kernel-text cap must be positive",
        ));
    }
    let mut buf = Vec::new();
    open_regular_file(path)?
        .take(cap.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > cap {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} exceeds {cap}-byte kernel-text cap", path.display()),
        ));
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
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
    use super::{
        capped_dir_entries, read_bounded_text, read_bounded_text_capped, read_kernel_text,
    };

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
        // A fifo must refuse, never block the open.
        #[cfg(unix)]
        {
            let fifo = dir.join("fifo");
            assert!(std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success());
            assert!(read_bounded_text(&fifo).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capped_attr_read_and_listing_bounds() {
        let dir = std::env::temp_dir().join(format!("crabby-capped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let attr = dir.join("vendor");
        std::fs::write(&attr, "0x8086\n").unwrap();
        assert_eq!(read_bounded_text_capped(&attr, 4096).unwrap(), "0x8086\n");
        std::fs::write(&attr, vec![b'x'; 4097]).unwrap();
        assert!(read_bounded_text_capped(&attr, 4096).is_err());
        #[cfg(unix)]
        {
            let fifo = dir.join("fifo-attr");
            assert!(std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success());
            assert!(read_bounded_text_capped(&fifo, 4096).is_err());
        }
        for i in 0..10 {
            std::fs::write(dir.join(format!("entry-{i}")), "x").unwrap();
        }
        assert_eq!(capped_dir_entries(&dir, 4).len(), 4);
        assert!(capped_dir_entries(&dir.join("missing"), 4).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kernel_text_is_lossy_and_capped() {
        let dir = std::env::temp_dir().join(format!("crabby-ktext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Non-UTF-8 mountpoint bytes must not fail the whole
        // mount-table read (empty table = refusal bypass).
        let mounts = dir.join("mounts");
        std::fs::write(&mounts, b"/dev/sda1 /mnt/\xff\xfe ext4 rw 0 0\n").unwrap();
        let text = read_kernel_text(&mounts, 4096).unwrap();
        assert!(text.starts_with("/dev/sda1 /mnt/"), "{text:?}");
        assert!(text.contains("ext4 rw 0 0"), "{text:?}");
        // Oversize is an error, never a truncated prefix: a
        // mount table cut at the cap could hide a mount a
        // refusal depends on. Exactly-at-cap still reads.
        let big = dir.join("big");
        std::fs::write(&big, vec![b'x'; 100_000]).unwrap();
        assert!(read_kernel_text(&big, 1024).is_err());
        let exact = dir.join("exact");
        std::fs::write(&exact, vec![b'x'; 1024]).unwrap();
        assert_eq!(read_kernel_text(&exact, 1024).unwrap().len(), 1024);
        assert!(read_kernel_text(&dir.join("missing"), 1024).is_err());
        assert!(read_kernel_text(&exact, 0).is_err());
        // A maximal cap must not overflow cap+1, and a fifo
        // must refuse instead of blocking or reading empty.
        assert_eq!(read_kernel_text(&exact, u64::MAX).unwrap().len(), 1024);
        assert_eq!(
            read_bounded_text_capped(&exact, u64::MAX).unwrap().len(),
            1024
        );
        #[cfg(unix)]
        {
            let fifo = dir.join("fifo-kernel");
            assert!(std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success());
            assert!(read_kernel_text(&fifo, 4096).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
