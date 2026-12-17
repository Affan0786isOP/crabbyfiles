//! Unix permission mode (chmod) read/write for the Explorer
//! Properties dialog.
//!
//! The mode is the 12 permission bits: setuid/setgid/sticky plus
//! owner/group/other rwx (`0o0000..=0o7777`). File-type bits from
//! `st_mode` are never part of the value. Symlinks are followed, the
//! same way `chmod(2)` follows them, so the mode read here is the
//! mode a subsequent [`set_unix_mode`] changes.
//!
//! On non-Unix platforms there is no Unix mode to read or set:
//! [`unix_mode`] returns `Ok(None)` and [`set_unix_mode`] returns
//! [`PermissionsError::Unsupported`] rather than pretending a change
//! happened (Windows attribute editing lives in the app, next to
//! `SetFileAttributesW`).

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// All bits a Unix permission mode may carry.
pub const MODE_MASK: u32 = 0o7777;

#[derive(Debug)]
pub enum PermissionsError {
    /// Mode had bits outside [`MODE_MASK`] (or an octal string did
    /// not parse as 3-4 octal digits within range).
    InvalidMode(u32),
    /// This platform has no Unix permission mode.
    Unsupported,
    Io(io::Error),
}

impl fmt::Display for PermissionsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PermissionsError::InvalidMode(mode) => {
                write!(f, "invalid Unix mode {mode:04o} (must be 0000-7777)")
            }
            PermissionsError::Unsupported => {
                write!(f, "Unix permissions are not supported on this platform")
            }
            PermissionsError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PermissionsError {}

impl From<io::Error> for PermissionsError {
    fn from(e: io::Error) -> Self {
        PermissionsError::Io(e)
    }
}

pub type PermissionsResult<T> = Result<T, PermissionsError>;

/// Reject modes carrying file-type or other non-permission bits
/// instead of silently masking them away.
pub fn validate_mode(mode: u32) -> PermissionsResult<u32> {
    if mode & !MODE_MASK != 0 {
        Err(PermissionsError::InvalidMode(mode))
    } else {
        Ok(mode)
    }
}

/// Parse an octal mode as typed by a user: 3 or 4 octal digits
/// (`"755"`, `"0755"`, `"4755"`), surrounding whitespace ignored.
/// Anything else (empty, 1-2 or 5+ digits, digits 8/9, signs,
/// `0o` prefixes) is rejected.
pub fn parse_octal_mode(text: &str) -> PermissionsResult<u32> {
    let text = text.trim();
    if !(3..=4).contains(&text.len()) || !text.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        // Report the numeric value when there is one so callers can
        // show what was rejected; unparseable input reports 0.
        let value = u32::from_str_radix(text, 8).unwrap_or(0);
        return Err(PermissionsError::InvalidMode(value));
    }
    let mode = u32::from_str_radix(text, 8).expect("3-4 octal digits fit in u32");
    validate_mode(mode)
}

/// `rwxr-xr-x` style symbolic mode, with s/S/t/T for special bits.
/// Bits outside [`MODE_MASK`] are ignored (callers pass a validated
/// mode; display must never panic on a raw `st_mode`).
pub fn symbolic_mode(mode: u32, is_dir: bool) -> String {
    let mode = mode & MODE_MASK;
    let mut out = String::with_capacity(10);
    out.push(if is_dir { 'd' } else { '-' });
    let bits = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    for (i, (bit, ch)) in bits.iter().enumerate() {
        let on = mode & bit != 0;
        let ch = match i {
            2 if mode & 0o4000 != 0 => {
                if on {
                    's'
                } else {
                    'S'
                }
            }
            5 if mode & 0o2000 != 0 => {
                if on {
                    's'
                } else {
                    'S'
                }
            }
            8 if mode & 0o1000 != 0 => {
                if on {
                    't'
                } else {
                    'T'
                }
            }
            _ => {
                if on {
                    *ch
                } else {
                    '-'
                }
            }
        };
        out.push(ch);
    }
    out
}

/// Current Unix mode of `path` (symlinks followed), or `Ok(None)`
/// on platforms without Unix modes. I/O errors (missing file,
/// dangling symlink, permission denied on a parent) are reported,
/// never collapsed into `None`, so the UI can distinguish "not
/// applicable here" from "could not be read".
pub fn unix_mode(path: &Path) -> PermissionsResult<Option<u32>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path)?;
        Ok(Some(meta.mode() & MODE_MASK))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(None)
    }
}

/// Set the Unix mode of `path` (symlinks followed, like `chmod`).
///
/// Returns the mode read back after the change. The kernel may
/// legitimately drop bits it will not grant (for example setgid
/// when the file's group is not one of the caller's groups), so
/// callers must compare the returned mode with the requested one
/// instead of assuming success means the exact mode stuck.
pub fn set_unix_mode(path: &Path, mode: u32) -> PermissionsResult<u32> {
    #[cfg_attr(not(unix), allow(unused_variables))]
    let mode = validate_mode(mode)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
        // Read back: this is the only honest "what is it now".
        unix_mode(path)?.ok_or(PermissionsError::Unsupported)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(PermissionsError::Unsupported)
    }
}

/// Whether one permission bit is set on every readable item of a
/// multi-selection, on some of them, or on none. This is the state
/// an indeterminate (tri-state) checkbox renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitState {
    All,
    Some,
    None,
}

/// Aggregate of the modes of a multi-selection. Unreadable items
/// (`None`) are counted separately and never folded into the
/// aggregate as a fake `0000`: a bit is [`BitState::All`] only when
/// every *readable* item carries it, and callers must surface the
/// unreadable count alongside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModeAggregate {
    /// Items whose mode was read.
    pub readable: usize,
    /// Items whose mode could not be read (or does not exist on
    /// this platform).
    pub unreadable: usize,
    /// Bits present on every readable item (bitwise AND).
    pub all_bits: u32,
    /// Bits present on at least one readable item (bitwise OR).
    pub any_bits: u32,
    /// The one mode every readable item shares, when they agree.
    /// `None` when they differ or nothing was readable.
    pub uniform: Option<u32>,
}

impl ModeAggregate {
    pub fn bit_state(&self, bit: u32) -> BitState {
        let bit = bit & MODE_MASK;
        if self.readable == 0 || self.any_bits & bit == 0 {
            BitState::None
        } else if self.all_bits & bit == bit {
            BitState::All
        } else {
            BitState::Some
        }
    }

    /// True when at least one bit differs between readable items.
    pub fn is_mixed(&self) -> bool {
        self.readable > 1 && self.uniform.is_none()
    }
}

/// Aggregate per-item modes (`None` = unreadable) for display.
pub fn aggregate_modes(modes: &[Option<u32>]) -> ModeAggregate {
    let mut agg = ModeAggregate {
        all_bits: MODE_MASK,
        ..ModeAggregate::default()
    };
    for mode in modes {
        match mode {
            Some(mode) => {
                let mode = mode & MODE_MASK;
                agg.readable += 1;
                agg.all_bits &= mode;
                agg.any_bits |= mode;
                agg.uniform = match agg.uniform {
                    None if agg.readable == 1 => Some(mode),
                    Some(u) if u == mode => Some(u),
                    _ => None,
                };
            }
            None => agg.unreadable += 1,
        }
    }
    if agg.readable == 0 {
        agg.all_bits = 0;
        agg.any_bits = 0;
        agg.uniform = None;
    }
    agg
}

/// Apply pending tri-state edits to one item's mode: bits in
/// `set_bits` are forced on, bits in `clear_bits` forced off, every
/// other bit keeps the item's own value (so a mixed bit the user
/// never touched stays mixed across the selection).
pub fn apply_bit_masks(mode: u32, set_bits: u32, clear_bits: u32) -> u32 {
    ((mode | set_bits) & !clear_bits) & MODE_MASK
}

/// One item whose mode actually changed in a batch, with the modes
/// read back before and after. This is the undo record: restoring
/// `from` per item reproduces the exact prior (possibly mixed)
/// state, not a uniform approximation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChmodChange {
    pub path: PathBuf,
    pub from: u32,
    pub to: u32,
}

/// Per-item outcome of a batch chmod. `actual` is always the mode
/// read back after the change, never the requested mode, so bits
/// the kernel dropped stay visible via [`Self::dropped_bits`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchChmodItem {
    pub path: PathBuf,
    pub requested: u32,
    /// Mode read before the change; `None` when it could not be
    /// read, in which case the item was skipped (changing a mode
    /// we cannot record would make the batch un-undoable).
    pub previous: Option<u32>,
    /// Mode read back after the change; `None` on failure.
    pub actual: Option<u32>,
    /// Failure description; `None` on success.
    pub error: Option<String>,
}

impl BatchChmodItem {
    pub fn succeeded(&self) -> bool {
        self.error.is_none() && self.actual.is_some()
    }

    pub fn changed(&self) -> bool {
        matches!((self.previous, self.actual), (Some(p), Some(a)) if p != a)
    }

    /// Requested bits the kernel did not grant (read-back proof).
    pub fn dropped_bits(&self) -> u32 {
        match self.actual {
            Some(actual) => self.requested & !actual,
            None => 0,
        }
    }
}

/// Outcome of [`apply_mode_batch`]: every item is reported, so a
/// partial failure is a fact the caller shows, not a silent skip.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BatchChmodReport {
    pub items: Vec<BatchChmodItem>,
}

impl BatchChmodReport {
    pub fn succeeded(&self) -> usize {
        self.items.iter().filter(|i| i.succeeded()).count()
    }

    pub fn failed(&self) -> usize {
        self.items.len() - self.succeeded()
    }

    pub fn changed(&self) -> usize {
        self.items.iter().filter(|i| i.changed()).count()
    }

    /// Items where the kernel dropped at least one requested bit.
    pub fn dropped(&self) -> usize {
        self.items.iter().filter(|i| i.dropped_bits() != 0).count()
    }

    pub fn all_succeeded(&self) -> bool {
        self.failed() == 0
    }

    /// Undo records for the items that actually changed, in batch
    /// order. One batch = one undo step built from these.
    pub fn undo_changes(&self) -> Vec<ChmodChange> {
        self.items
            .iter()
            .filter(|i| i.changed())
            .map(|i| ChmodChange {
                path: i.path.clone(),
                from: i.previous.expect("changed implies previous read"),
                to: i.actual.expect("changed implies actual read"),
            })
            .collect()
    }
}

/// Chmod many items, each to its own requested mode (tri-state
/// edits produce per-item targets; an octal override produces the
/// same target for all). Every requested mode is validated before
/// anything is touched. Items are then processed independently:
/// one failure never stops the rest, and the report carries the
/// per-item read-back or error.
pub fn apply_mode_batch(requests: &[(PathBuf, u32)]) -> PermissionsResult<BatchChmodReport> {
    for (_, mode) in requests {
        validate_mode(*mode)?;
    }
    let mut report = BatchChmodReport::default();
    for (path, requested) in requests {
        let requested = *requested;
        let item = match unix_mode(path) {
            Ok(Some(previous)) => {
                if previous == requested {
                    BatchChmodItem {
                        path: path.clone(),
                        requested,
                        previous: Some(previous),
                        actual: Some(previous),
                        error: None,
                    }
                } else {
                    match set_unix_mode(path, requested) {
                        Ok(actual) => BatchChmodItem {
                            path: path.clone(),
                            requested,
                            previous: Some(previous),
                            actual: Some(actual),
                            error: None,
                        },
                        Err(e) => BatchChmodItem {
                            path: path.clone(),
                            requested,
                            previous: Some(previous),
                            actual: None,
                            error: Some(e.to_string()),
                        },
                    }
                }
            }
            Ok(None) => BatchChmodItem {
                path: path.clone(),
                requested,
                previous: None,
                actual: None,
                error: Some(PermissionsError::Unsupported.to_string()),
            },
            Err(e) => BatchChmodItem {
                path: path.clone(),
                requested,
                previous: None,
                actual: None,
                error: Some(e.to_string()),
            },
        };
        report.items.push(item);
    }
    Ok(report)
}

/// Chmod every path to the same mode (the octal-override case).
pub fn apply_uniform_mode(paths: &[PathBuf], mode: u32) -> PermissionsResult<BatchChmodReport> {
    let requests: Vec<(PathBuf, u32)> = paths.iter().map(|p| (p.clone(), mode)).collect();
    apply_mode_batch(&requests)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;

    #[test]
    fn validate_mode_bounds() {
        assert_eq!(validate_mode(0).unwrap(), 0);
        assert_eq!(validate_mode(0o7777).unwrap(), 0o7777);
        assert_eq!(validate_mode(0o644).unwrap(), 0o644);
        // File-type bits (e.g. a raw st_mode) are rejected, not masked.
        assert!(matches!(
            validate_mode(0o100644),
            Err(PermissionsError::InvalidMode(0o100644))
        ));
        assert!(validate_mode(0o10000).is_err());
        assert!(validate_mode(u32::MAX).is_err());
    }

    #[test]
    fn parse_octal_modes() {
        assert_eq!(parse_octal_mode("755").unwrap(), 0o755);
        assert_eq!(parse_octal_mode("0755").unwrap(), 0o755);
        assert_eq!(parse_octal_mode("4755").unwrap(), 0o4755);
        assert_eq!(parse_octal_mode(" 640 ").unwrap(), 0o640);
        assert_eq!(parse_octal_mode("000").unwrap(), 0);
        for bad in ["", "7", "75", "00755", "888", "79a", "-755", "0o755", "rwx"] {
            assert!(parse_octal_mode(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn symbolic_modes() {
        assert_eq!(symbolic_mode(0o755, false), "-rwxr-xr-x");
        assert_eq!(symbolic_mode(0o644, false), "-rw-r--r--");
        assert_eq!(symbolic_mode(0o700, true), "drwx------");
        assert_eq!(symbolic_mode(0o4755, false), "-rwsr-xr-x");
        assert_eq!(symbolic_mode(0o2755, true), "drwxr-sr-x");
        assert_eq!(symbolic_mode(0o1777, true), "drwxrwxrwt");
        assert_eq!(symbolic_mode(0o4644, false), "-rwSr--r--");
        assert_eq!(symbolic_mode(0, false), "----------");
        // Raw st_mode input displays the permission bits only.
        assert_eq!(symbolic_mode(0o100644, false), "-rw-r--r--");
    }

    #[cfg(unix)]
    #[test]
    fn chmod_round_trip_file_and_dir() {
        let dir = TempDir::new("perms-roundtrip");
        let file = dir.write("a.txt", b"hello");
        let sub = dir.mkdir("sub");

        for mode in [0o644, 0o600, 0o755, 0o400, 0o777] {
            let actual = set_unix_mode(&file, mode).unwrap();
            assert_eq!(actual, mode, "readback for {mode:04o}");
            assert_eq!(unix_mode(&file).unwrap(), Some(mode));
        }
        for mode in [0o755, 0o700, 0o750, 0o1777] {
            let actual = set_unix_mode(&sub, mode).unwrap();
            assert_eq!(actual, mode, "dir readback for {mode:04o}");
            assert_eq!(unix_mode(&sub).unwrap(), Some(mode));
        }
        // Restore writability so TempDir cleanup cannot be blocked
        // by a read-only parent on strict setups.
        set_unix_mode(&sub, 0o755).unwrap();
        set_unix_mode(&file, 0o644).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn chmod_special_bits_round_trip() {
        let dir = TempDir::new("perms-special");
        let file = dir.write("tool", b"#!/bin/sh\n");
        // Sticky and setuid on an owned file stick on Linux; setgid
        // may be dropped by the kernel when the group is foreign, so
        // only assert the readback is a subset of what was asked.
        // Sandboxed builders (Nix) refuse special-bit chmod with
        // EPERM; that is an environment limit, not a code failure.
        match set_unix_mode(&file, 0o4755) {
            Ok(mode) => assert_eq!(mode, 0o4755),
            Err(PermissionsError::Io(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                return;
            }
            Err(e) => panic!("setuid chmod failed: {e:?}"),
        }
        assert_eq!(set_unix_mode(&file, 0o1755).unwrap(), 0o1755);
        let actual = set_unix_mode(&file, 0o2755).unwrap();
        assert_eq!(actual & !0o2755, 0, "no bits invented: {actual:04o}");
        assert_eq!(actual & 0o777, 0o755);
        set_unix_mode(&file, 0o644).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn chmod_invalid_mode_and_missing_path() {
        let dir = TempDir::new("perms-invalid");
        let file = dir.write("a.txt", b"x");
        let before = unix_mode(&file).unwrap();
        assert!(matches!(
            set_unix_mode(&file, 0o100644),
            Err(PermissionsError::InvalidMode(_))
        ));
        assert_eq!(unix_mode(&file).unwrap(), before, "file untouched");

        let missing = dir.path().join("nope.txt");
        assert!(matches!(
            set_unix_mode(&missing, 0o644),
            Err(PermissionsError::Io(_))
        ));
        assert!(matches!(unix_mode(&missing), Err(PermissionsError::Io(_))));
    }

    #[cfg(unix)]
    #[test]
    fn chmod_follows_symlink_to_target() {
        let dir = TempDir::new("perms-symlink");
        let file = dir.write("real.txt", b"x");
        set_unix_mode(&file, 0o644).unwrap();
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(unix_mode(&link).unwrap(), Some(0o644));
        assert_eq!(set_unix_mode(&link, 0o600).unwrap(), 0o600);
        assert_eq!(unix_mode(&file).unwrap(), Some(0o600), "target changed");
        set_unix_mode(&file, 0o644).unwrap();
    }

    #[test]
    fn aggregate_all_some_none_and_unreadable() {
        // 0644, 0755, 0600, unreadable: owner read/write on all
        // readable, owner execute / group read / other read on
        // some, group write and sticky on none.
        let agg = aggregate_modes(&[Some(0o644), Some(0o755), Some(0o600), None]);
        assert_eq!(agg.readable, 3);
        assert_eq!(agg.unreadable, 1);
        assert_eq!(agg.all_bits, 0o600);
        assert_eq!(agg.any_bits, 0o755);
        assert_eq!(agg.uniform, None);
        assert!(agg.is_mixed());
        assert_eq!(agg.bit_state(0o400), BitState::All);
        assert_eq!(agg.bit_state(0o100), BitState::Some);
        assert_eq!(agg.bit_state(0o040), BitState::Some);
        assert_eq!(agg.bit_state(0o020), BitState::None);
        assert_eq!(agg.bit_state(0o1000), BitState::None);
        // Special bits aggregate the same way.
        let agg = aggregate_modes(&[Some(0o4755), Some(0o2755), Some(0o1755)]);
        assert_eq!(agg.bit_state(0o4000), BitState::Some);
        assert_eq!(agg.bit_state(0o2000), BitState::Some);
        assert_eq!(agg.bit_state(0o1000), BitState::Some);
        assert_eq!(agg.bit_state(0o400), BitState::All);
    }

    #[test]
    fn aggregate_uniform_and_empty() {
        let agg = aggregate_modes(&[Some(0o640), Some(0o640)]);
        assert_eq!(agg.uniform, Some(0o640));
        assert!(!agg.is_mixed());
        assert_eq!(agg.bit_state(0o040), BitState::All);
        assert_eq!(agg.bit_state(0o004), BitState::None);
        // Nothing readable: no fake 0000 uniform mode.
        let agg = aggregate_modes(&[None, None]);
        assert_eq!(agg.readable, 0);
        assert_eq!(agg.unreadable, 2);
        assert_eq!(agg.uniform, None);
        assert_eq!(agg.all_bits, 0);
        assert_eq!(agg.bit_state(0o400), BitState::None);
        assert_eq!(aggregate_modes(&[]), ModeAggregate::default());
        // Raw st_mode bits are masked, never aggregated as perms.
        assert_eq!(aggregate_modes(&[Some(0o100644)]).uniform, Some(0o644));
    }

    #[test]
    fn bit_masks_preserve_untouched_mixed_bits() {
        // Force group-write on, other-read off; the rest is the
        // item's own, so two different items stay different.
        assert_eq!(apply_bit_masks(0o644, 0o020, 0o004), 0o660);
        assert_eq!(apply_bit_masks(0o600, 0o020, 0o004), 0o620);
        assert_eq!(apply_bit_masks(0o7777, 0, 0o7777), 0);
        assert_eq!(apply_bit_masks(0, 0o7777, 0), 0o7777);
    }

    #[cfg(unix)]
    #[test]
    fn batch_apply_readback_and_undo_records() {
        let dir = TempDir::new("perms-batch");
        let a = dir.write("a.txt", b"a");
        let b = dir.write("b.txt", b"b");
        let sub = dir.mkdir("sub");
        set_unix_mode(&a, 0o644).unwrap();
        set_unix_mode(&b, 0o600).unwrap();
        set_unix_mode(&sub, 0o755).unwrap();
        // Per-item targets (tri-state style): a gains group-write,
        // b unchanged, sub gains sticky.
        let report = apply_mode_batch(&[
            (a.clone(), 0o664),
            (b.clone(), 0o600),
            (sub.clone(), 0o1755),
        ])
        .unwrap();
        assert!(report.all_succeeded());
        assert_eq!(report.succeeded(), 3);
        assert_eq!(report.changed(), 2, "unchanged item is not a change");
        assert_eq!(report.dropped(), 0);
        assert_eq!(unix_mode(&a).unwrap(), Some(0o664));
        assert_eq!(unix_mode(&sub).unwrap(), Some(0o1755));
        let undo = report.undo_changes();
        assert_eq!(undo.len(), 2);
        assert_eq!(
            undo[0],
            ChmodChange {
                path: a.clone(),
                from: 0o644,
                to: 0o664
            }
        );
        assert_eq!(undo[1].from, 0o755);
        // Uniform (octal override) application.
        let report = apply_uniform_mode(&[a.clone(), b.clone()], 0o640).unwrap();
        assert!(report.all_succeeded());
        assert_eq!(unix_mode(&a).unwrap(), Some(0o640));
        assert_eq!(unix_mode(&b).unwrap(), Some(0o640));
        set_unix_mode(&sub, 0o755).unwrap();
        set_unix_mode(&a, 0o644).unwrap();
        set_unix_mode(&b, 0o644).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn batch_partial_failure_reports_each_item() {
        let dir = TempDir::new("perms-batch-partial");
        let a = dir.write("a.txt", b"a");
        set_unix_mode(&a, 0o644).unwrap();
        let missing = dir.path().join("gone.txt");
        let report = apply_mode_batch(&[(a.clone(), 0o600), (missing.clone(), 0o600)]).unwrap();
        assert!(!report.all_succeeded());
        assert_eq!(report.succeeded(), 1);
        assert_eq!(report.failed(), 1);
        assert_eq!(unix_mode(&a).unwrap(), Some(0o600), "good item applied");
        let bad = &report.items[1];
        assert_eq!(bad.path, missing);
        assert_eq!(bad.previous, None, "unreadable item skipped, not faked");
        assert_eq!(bad.actual, None);
        assert!(bad.error.is_some());
        assert_eq!(report.undo_changes().len(), 1);
        // An invalid mode anywhere rejects the whole batch before
        // anything is touched.
        assert!(matches!(
            apply_mode_batch(&[(a.clone(), 0o644), (a.clone(), 0o100644)]),
            Err(PermissionsError::InvalidMode(_))
        ));
        assert_eq!(unix_mode(&a).unwrap(), Some(0o600), "batch not started");
        set_unix_mode(&a, 0o644).unwrap();
    }

    #[cfg(not(unix))]
    #[test]
    fn non_unix_is_honestly_unsupported() {
        let dir = TempDir::new("perms-nonunix");
        let file = dir.write("a.txt", b"x");
        assert_eq!(unix_mode(&file).unwrap(), None);
        assert!(matches!(
            set_unix_mode(&file, 0o644),
            Err(PermissionsError::Unsupported)
        ));
        // Validation still runs before the platform check.
        assert!(matches!(
            set_unix_mode(&file, 0o100644),
            Err(PermissionsError::InvalidMode(_))
        ));
        // Batch apply reports unsupported per item, never success.
        let report = apply_uniform_mode(std::slice::from_ref(&file), 0o644).unwrap();
        assert_eq!(report.succeeded(), 0);
        assert_eq!(report.failed(), 1);
        assert!(report.undo_changes().is_empty());
    }
}
