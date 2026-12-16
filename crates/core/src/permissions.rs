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
use std::path::Path;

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
        assert_eq!(set_unix_mode(&file, 0o4755).unwrap(), 0o4755);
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
    }
}
