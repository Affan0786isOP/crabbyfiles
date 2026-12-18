//! Drag-and-drop seam bridge (Leap 8): produce and consume
//! the name-list files the guest-agent daemon's drag-drop
//! seam syncs (`--drag-drop-dir DIR`, containing `outbox`
//! and `inbox`), the drag-drop analogue of the windows-feed
//! producer in [`crate::window_feed`] and the clipboard
//! bridge in [`crate::clipboard_bridge`].
//!
//! The protocol carries file *names* only, never paths and
//! never file contents ([`crate::guest_agent::DragDropOffer`]
//! is base names, validated by the same rule at encode,
//! decode, and here). The seam keeps that honesty end to
//! end:
//!
//! - Outbox (guest -> host): an operator bridge writes one
//!   base name per line to `DIR/outbox` when the guest user
//!   starts a drag the host should see; the daemon announces
//!   it as a `DragDropOffer`. [`write_drag_outbox`] is the
//!   producer: names are validated against exactly what the
//!   daemon will announce (protocol name rule, duplicate
//!   refusal, [`MAX_DRAG_FILES`] cap) and written atomically
//!   at 0600, so an offer the daemon would skip and count
//!   as a seam error is refused here instead.
//! - Inbox (host -> guest): the daemon records inbound host
//!   offers to `DIR/inbox`, one base name per line, and
//!   never materializes files. [`read_drag_inbox`] is the
//!   consumer: it returns the recorded names for an operator
//!   bridge to act on (fetch the real files through a
//!   shared folder, prompt the user, …). Nothing here
//!   creates, copies, or opens the named files.
//!
//! An empty outbox means "no current offer": the protocol
//! has no retract message, so clearing the outbox stops
//! future announcements but does not unsend an offer the
//! host already saw — the host treats an offer as a
//! point-in-time drag start, matching how a real drag
//! either drops or is cancelled host-side.

use crate::guest_agent::validate_drag_names;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Seam file names inside the drag-drop directory.
pub const DRAG_OUTBOX_FILE: &str = "outbox";
pub const DRAG_INBOX_FILE: &str = "inbox";

/// Byte cap for a seam name list: [`crate::guest_agent::MAX_DRAG_FILES`]
/// names of at most [`crate::guest_agent::MAX_NAME_BYTES`]
/// bytes plus a newline each fits well inside 16 KiB.
pub const MAX_DRAG_SEAM_BYTES: u64 = 16 * 1024;

pub fn drag_outbox_path(dir: &Path) -> PathBuf {
    dir.join(DRAG_OUTBOX_FILE)
}

pub fn drag_inbox_path(dir: &Path) -> PathBuf {
    dir.join(DRAG_INBOX_FILE)
}

/// Parse a seam name list: one base name per line, blank
/// lines skipped, CRLF tolerated. A name starting with `#`
/// is a real file name, not a comment, so there is no
/// comment syntax. Every name must pass the protocol
/// drag-drop name rule; duplicates and lists over the
/// protocol cap refuse whole — a torn or hostile list is
/// never partially announced.
pub fn parse_drag_names(text: &str) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if names.iter().any(|n| n == line) {
            return Err(format!(
                "drag-drop seam line {}: duplicate file name {line:?}",
                index + 1
            ));
        }
        names.push(line.to_string());
    }
    validate_drag_names(&names)?;
    Ok(names)
}

/// Format a name list for the seam, validating first so a
/// producer can never write a list the daemon would refuse.
/// Empty formats as an empty file ("no current offer").
pub fn format_drag_names(names: &[String]) -> Result<String, String> {
    validate_drag_names(names)?;
    let mut seen: Vec<&String> = Vec::new();
    for name in names {
        if seen.contains(&name) {
            return Err(format!("duplicate drag-drop file name {name:?}"));
        }
        seen.push(name);
    }
    let mut out = String::new();
    for name in names {
        out.push_str(name);
        out.push('\n');
    }
    Ok(out)
}

/// Read and parse a seam name-list file: bounded,
/// regular-file-only, symlink-refusing (the crate's store
/// reader), UTF-8 required. A missing file is an error
/// here; callers that treat absence as "no offer" check
/// existence first, matching the daemon.
pub fn read_drag_names(path: &Path) -> Result<Vec<String>, String> {
    let file = crate::textfmt::open_store_file(path, "drag-drop seam")
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let mut buf = Vec::new();
    file.take(MAX_DRAG_SEAM_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if buf.len() as u64 > MAX_DRAG_SEAM_BYTES {
        return Err(format!(
            "{} is over the {MAX_DRAG_SEAM_BYTES}-byte seam cap; refusing whole",
            path.display()
        ));
    }
    let text =
        String::from_utf8(buf).map_err(|_| format!("{} is not valid UTF-8", path.display()))?;
    parse_drag_names(&text)
}

/// Recorded host->guest offer names from `DIR/inbox`, for
/// an operator bridge to act on. A missing inbox is an
/// empty list (no offer recorded yet), not an error.
pub fn read_drag_inbox(dir: &Path) -> Result<Vec<String>, String> {
    let path = drag_inbox_path(dir);
    if !path.exists() {
        return Ok(Vec::new());
    }
    read_drag_names(&path)
}

/// Atomically replace a seam name-list file: unique temp
/// file in the same directory, 0600 on Unix, rename over.
/// A symlinked parent component or a symlinked seam file
/// itself is refused, matching the other seam writers, so
/// a planted link cannot redirect the write or be followed
/// into a victim file.
pub fn write_drag_names(path: &Path, names: &[String]) -> Result<(), String> {
    let text = format_drag_names(names)?;
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to write drag-drop seam through symlink {}",
                path.display()
            ));
        }
        if !meta.is_file() {
            return Err(format!("{} exists and is not a file", path.display()));
        }
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    crate::detection::refuse_symlinked_dir_components(parent, "drag-drop seam parent directory")?;
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("{} has no file name", path.display()))?
        .to_string_lossy()
        .into_owned();
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut last_collision = String::new();
    for _ in 0..16 {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = parent.join(format!(
            ".{file_name}.crabby-tmp-{}-{nanos}-{seq}",
            std::process::id()
        ));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = match opts.open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_collision = format!("cannot create {}: {e}", tmp.display());
                continue;
            }
            Err(e) => return Err(format!("cannot create {}: {e}", tmp.display())),
        };
        use std::io::Write;
        let written = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()));
        drop(file);
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        return std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("cannot replace {}: {e}", path.display())
        });
    }
    Err(format!(
        "cannot create a unique drag-drop temp file next to {}: {last_collision}",
        path.display()
    ))
}

/// Producer side: record `names` as the current guest->host
/// offer in `DIR/outbox`. The directory must already exist
/// as a plain directory (no symlinked components); it is
/// never created implicitly, so a typo cannot scatter seam
/// files. An empty list clears the offer.
pub fn write_drag_outbox(dir: &Path, names: &[String]) -> Result<(), String> {
    crate::detection::refuse_symlinked_dir_components(dir, "drag-drop directory")?;
    write_drag_names(&drag_outbox_path(dir), names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_and_format_round_trip() {
        let list = names(&["report.pdf", "#notes.txt", "photo 1.png"]);
        let text = format_drag_names(&list).unwrap();
        assert_eq!(text, "report.pdf\n#notes.txt\nphoto 1.png\n");
        assert_eq!(parse_drag_names(&text).unwrap(), list);
        assert_eq!(parse_drag_names("").unwrap().len(), 0);
        assert_eq!(
            parse_drag_names("\n\na.txt\r\n\n").unwrap(),
            names(&["a.txt"])
        );
        assert_eq!(format_drag_names(&[]).unwrap(), "");
    }

    #[test]
    fn parse_refuses_hostile_names() {
        for bad in [
            "dir/file.txt\n",
            "dir\\file.txt\n",
            "../secret\n",
            "a.txt:stream\n",
            "CON.txt\n",
            "trailing. \n",
            "dup.txt\ndup.txt\n",
        ] {
            assert!(parse_drag_names(bad).is_err(), "must refuse {bad:?}");
        }
        let over: Vec<String> = (0..=crate::guest_agent::MAX_DRAG_FILES)
            .map(|i| format!("f{i}.txt"))
            .collect();
        assert!(format_drag_names(&over).is_err(), "over the file cap");
        assert!(
            format_drag_names(&names(&["a.txt", "a.txt"])).is_err(),
            "duplicate"
        );
    }

    #[cfg(unix)]
    #[test]
    fn seam_write_is_atomic_0600_and_refuses_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("crabby-drag-drop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        write_drag_outbox(&dir, &names(&["a.txt", "b.png"])).unwrap();
        let outbox = drag_outbox_path(&dir);
        assert_eq!(std::fs::read_to_string(&outbox).unwrap(), "a.txt\nb.png\n");
        assert_eq!(
            std::fs::metadata(&outbox).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            read_drag_names(&outbox).unwrap(),
            names(&["a.txt", "b.png"])
        );

        // Missing inbox is empty, not an error.
        assert_eq!(read_drag_inbox(&dir).unwrap().len(), 0);
        write_drag_names(&drag_inbox_path(&dir), &names(&["from-host.txt"])).unwrap();
        assert_eq!(read_drag_inbox(&dir).unwrap(), names(&["from-host.txt"]));

        // Symlinked seam target refused, victim intact.
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, "victim").unwrap();
        let link = dir.join("link-outbox");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(write_drag_names(&link, &names(&["x.txt"])).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "victim");

        // Symlinked seam directory refused.
        let dir_link = dir.join("dir-link");
        std::os::unix::fs::symlink(&dir, &dir_link).unwrap();
        assert!(write_drag_outbox(&dir_link, &names(&["x.txt"])).is_err());

        // Missing directory refused, never created.
        let missing = dir.join("nope");
        assert!(write_drag_outbox(&missing, &names(&["x.txt"])).is_err());
        assert!(!missing.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
