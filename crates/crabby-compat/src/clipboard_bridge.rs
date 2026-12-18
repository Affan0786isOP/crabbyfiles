//! Clipboard-seam bridge (Leap 8): produce and consume the
//! clipboard file the guest-agent daemon's clipboard seam
//! syncs (`--clipboard-file`), the clipboard analogue of the
//! windows-feed producer in [`crate::window_feed`].
//!
//! The daemon honestly offers the clipboard cap only when an
//! operator maintains a clipboard seam file; until now
//! nothing in-tree produced that file from a real guest
//! clipboard or applied host-originated seam bytes back to
//! one, so the seam was hand-written bytes. This module is
//! the bridge an operator (or a guest service unit) drives:
//!
//! - Intake: bytes piped from a real clipboard reader
//!   (`xclip -selection clipboard -o`, `xsel --clipboard
//!   --output`, `wl-paste --no-newline`) are validated
//!   against exactly what the daemon will announce
//!   ([`crate::guest_agent_daemon::classify_clipboard_payload`]
//!   plus the seam byte cap) and written to the seam file
//!   atomically at 0600. Intake that the daemon would skip
//!   and count as a seam error — binary garbage, control
//!   characters, a truncated PNG, anything over the cap —
//!   is refused here instead of silently never syncing.
//! - Apply-plan: for host-originated seam bytes, emit the
//!   exact clipboard-writer invocation
//!   (`xclip -selection clipboard -i`, `xsel --clipboard
//!   --input`, `wl-copy`) with the seam path shell-quoted
//!   and the format target made explicit (PNG needs
//!   `-t image/png` / `--type image/png`; `xsel` has no
//!   image target, so a PNG apply-plan for it refuses
//!   rather than pasting PNG bytes as text).
//!
//! It spawns no clipboard tool itself, in either direction:
//! the operator pipes reader output in and runs the printed
//! apply command, so there is no spawn surface here and
//! fixture bytes are exact evidence. Clipboard contents are
//! never printed by this module or its CLI — only byte
//! counts and formats — because seam bytes are whatever the
//! user last copied. A file list is never inferred from
//! intake bytes, matching the daemon: it is
//! indistinguishable from text.

use crate::guest_agent::ClipboardFormat;
use crate::guest_agent_daemon::{classify_clipboard_payload, MAX_CLIPBOARD_FILE_BYTES};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A guest clipboard tool family the bridge can take intake
/// from and plan applies for. `Wl` is wl-clipboard: reads
/// are `wl-paste`, writes are `wl-copy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardTool {
    Xclip,
    Xsel,
    Wl,
}

impl ClipboardTool {
    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "xclip" => Some(Self::Xclip),
            "xsel" => Some(Self::Xsel),
            "wl" => Some(Self::Wl),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Xclip => "xclip",
            Self::Xsel => "xsel",
            Self::Wl => "wl",
        }
    }
    /// The reader command whose stdout is piped into intake.
    /// Printed for operators; never spawned by this module.
    /// `wl-paste` needs `--no-newline` or it appends a
    /// newline that was never on the clipboard; intake takes
    /// bytes verbatim and never trims, because a trailing
    /// newline can also be real clipboard content.
    pub fn read_command(self) -> &'static str {
        match self {
            Self::Xclip => "xclip -selection clipboard -o",
            Self::Xsel => "xsel --clipboard --output",
            Self::Wl => "wl-paste --no-newline",
        }
    }
    /// The writer command an apply-plan feeds the seam file
    /// to, for the given format. `None` when the tool cannot
    /// honestly offer that format (`xsel` is text-only).
    fn write_command(self, format: ClipboardFormat) -> Option<&'static str> {
        match (self, format) {
            (Self::Xclip, ClipboardFormat::Text) => Some("xclip -selection clipboard -i"),
            (Self::Xclip, ClipboardFormat::Png) => {
                Some("xclip -selection clipboard -t image/png -i")
            }
            (Self::Xsel, ClipboardFormat::Text) => Some("xsel --clipboard --input"),
            (Self::Xsel, ClipboardFormat::Png) => None,
            (Self::Wl, ClipboardFormat::Text) => Some("wl-copy"),
            (Self::Wl, ClipboardFormat::Png) => Some("wl-copy --type image/png"),
            (_, ClipboardFormat::FileList) => None,
        }
    }
}

/// Validate clipboard intake/seam bytes against exactly
/// what the daemon will announce: non-empty, within the
/// seam byte cap, and classifiable as validated text or
/// validated PNG. Returns the format the daemon will use.
pub fn validate_clipboard_bytes(data: &[u8]) -> Result<ClipboardFormat, String> {
    if data.is_empty() {
        return Err(
            "clipboard intake is empty; an empty seam announces nothing — \
             refusing to sync an empty clipboard"
                .into(),
        );
    }
    if data.len() as u64 > MAX_CLIPBOARD_FILE_BYTES {
        return Err(format!(
            "clipboard intake is {} bytes, over the {MAX_CLIPBOARD_FILE_BYTES}-byte seam cap",
            data.len()
        ));
    }
    classify_clipboard_payload(data)
}

/// Read clipboard intake bytes from a regular file
/// (bounded, fifo/symlink-safe via the crate's store
/// reader) or, when `path` is `None`, from stdin under the
/// same byte cap. Bytes are returned verbatim; validation
/// is [`validate_clipboard_bytes`]'s job.
pub fn read_clipboard_input(path: Option<&Path>) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    match path {
        Some(path) => {
            let mut file = crate::textfmt::open_store_file(path, "clipboard input")
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            file.by_ref()
                .take(MAX_CLIPBOARD_FILE_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        }
        None => {
            std::io::stdin()
                .lock()
                .take(MAX_CLIPBOARD_FILE_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("cannot read clipboard intake from stdin: {e}"))?;
        }
    }
    if bytes.len() as u64 > MAX_CLIPBOARD_FILE_BYTES {
        return Err(format!(
            "clipboard intake is over the {MAX_CLIPBOARD_FILE_BYTES}-byte seam cap"
        ));
    }
    Ok(bytes)
}

/// Atomically replace the clipboard seam file with
/// validated intake bytes: unique temp file in the same
/// directory, 0600 on Unix, rename over. A symlinked
/// parent component or a symlinked seam file itself is
/// refused, matching the windows-feed writer — a planted
/// link must not redirect clipboard bytes elsewhere.
/// Returns the format the daemon will announce.
pub fn write_clipboard_seam(path: &Path, data: &[u8]) -> Result<ClipboardFormat, String> {
    let format = validate_clipboard_bytes(data)?;
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to write clipboard seam through symlink {}",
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
    crate::detection::refuse_symlinked_dir_components(parent, "clipboard seam parent directory")?;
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
            .write_all(data)
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()));
        drop(file);
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        return std::fs::rename(&tmp, path).map(|()| format).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("cannot replace {}: {e}", path.display())
        });
    }
    Err(format!(
        "cannot create a unique clipboard temp file next to {}: {last_collision}",
        path.display()
    ))
}

/// POSIX single-quote a path for the printed apply command.
/// A path that is not valid UTF-8 cannot be printed
/// honestly, so it refuses instead of lossy-quoting.
fn shell_quote(path: &Path) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| format!("{} is not valid UTF-8; cannot quote it", path.display()))?;
    Ok(format!("'{}'", text.replace('\'', "'\\''")))
}

/// The exact command an operator runs to apply the seam
/// file's current bytes to the guest clipboard with `tool`.
/// The seam is read and validated first, so the plan is
/// format-aware and never points a text writer at PNG
/// bytes. Nothing is executed; the returned line is the
/// whole plan.
pub fn clipboard_apply_plan(tool: ClipboardTool, seam: &Path) -> Result<String, String> {
    let data = read_clipboard_input(Some(seam))?;
    let format = validate_clipboard_bytes(&data).map_err(|e| {
        format!(
            "seam {} does not hold announceable clipboard bytes: {e}",
            seam.display()
        )
    })?;
    let command = tool.write_command(format).ok_or_else(|| {
        format!(
            "{} cannot apply a {} clipboard; use xclip or wl for image clipboard bytes",
            tool.label(),
            format.label()
        )
    })?;
    Ok(format!("{command} < {}", shell_quote(seam)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes() -> Vec<u8> {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&2u32.to_be_bytes());
        png.extend_from_slice(&3u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        png
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-clipbridge-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tool_parse_and_commands_are_exact() {
        assert_eq!(ClipboardTool::parse("xclip"), Some(ClipboardTool::Xclip));
        assert_eq!(ClipboardTool::parse("xsel"), Some(ClipboardTool::Xsel));
        assert_eq!(ClipboardTool::parse("wl"), Some(ClipboardTool::Wl));
        assert_eq!(ClipboardTool::parse("pbcopy"), None);
        assert_eq!(
            ClipboardTool::Xclip.read_command(),
            "xclip -selection clipboard -o"
        );
        assert_eq!(ClipboardTool::Wl.read_command(), "wl-paste --no-newline");
        assert_eq!(
            ClipboardTool::Xclip.write_command(ClipboardFormat::Png),
            Some("xclip -selection clipboard -t image/png -i")
        );
        assert_eq!(
            ClipboardTool::Xsel.write_command(ClipboardFormat::Png),
            None
        );
    }

    #[test]
    fn intake_validation_matches_daemon_announce_rules() {
        assert_eq!(
            validate_clipboard_bytes(b"hello\nworld").unwrap(),
            ClipboardFormat::Text
        );
        assert_eq!(
            validate_clipboard_bytes(&png_bytes()).unwrap(),
            ClipboardFormat::Png
        );
        assert!(validate_clipboard_bytes(b"").is_err(), "empty refuses");
        assert!(
            validate_clipboard_bytes(&[0xff, 0xfe, 0x00]).is_err(),
            "binary refuses"
        );
        assert!(
            validate_clipboard_bytes(b"\x1b[31mred").is_err(),
            "escapes refuse"
        );
        assert!(
            validate_clipboard_bytes(b"\x89PNG\r\n\x1a\nrest").is_err(),
            "PNG magic without IHDR refuses"
        );
        let oversize = vec![b'a'; MAX_CLIPBOARD_FILE_BYTES as usize + 1];
        assert!(validate_clipboard_bytes(&oversize).is_err(), "cap refuses");
        let at_cap = vec![b'a'; MAX_CLIPBOARD_FILE_BYTES as usize];
        assert_eq!(
            validate_clipboard_bytes(&at_cap).unwrap(),
            ClipboardFormat::Text
        );
    }

    #[test]
    fn seam_write_is_atomic_0600_and_refuses_symlinks() {
        let dir = temp_dir("write");
        let seam = dir.join("clipboard.seam");
        let format = write_clipboard_seam(&seam, b"copied text").unwrap();
        assert_eq!(format, ClipboardFormat::Text);
        assert_eq!(std::fs::read(&seam).unwrap(), b"copied text");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&seam).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Invalid intake writes nothing.
        assert!(write_clipboard_seam(&seam, &[0xff, 0x00]).is_err());
        assert_eq!(std::fs::read(&seam).unwrap(), b"copied text");

        #[cfg(unix)]
        {
            // Symlinked seam target: refused, victim intact.
            let victim = dir.join("victim");
            std::fs::write(&victim, b"victim").unwrap();
            let link = dir.join("link.seam");
            std::os::unix::fs::symlink(&victim, &link).unwrap();
            assert!(write_clipboard_seam(&link, b"new").is_err());
            assert_eq!(std::fs::read(&victim).unwrap(), b"victim");
            // Symlinked parent component: refused, nothing
            // created in the target directory.
            let real = dir.join("real");
            std::fs::create_dir(&real).unwrap();
            let dir_link = dir.join("dir-link");
            std::os::unix::fs::symlink(&real, &dir_link).unwrap();
            assert!(write_clipboard_seam(&dir_link.join("clip.seam"), b"new").is_err());
            assert!(!real.join("clip.seam").exists());
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_plan_is_format_aware_and_quoted() {
        let dir = temp_dir("plan");
        let seam = dir.join("clip board's.seam");
        write_clipboard_seam(&seam, b"text bytes").unwrap();
        let plan = clipboard_apply_plan(ClipboardTool::Xclip, &seam).unwrap();
        assert_eq!(
            plan,
            format!(
                "xclip -selection clipboard -i < '{}'",
                seam.display().to_string().replace('\'', "'\\''")
            )
        );
        assert_eq!(
            clipboard_apply_plan(ClipboardTool::Wl, &seam).unwrap(),
            format!(
                "wl-copy < '{}'",
                seam.display().to_string().replace('\'', "'\\''")
            )
        );

        let png_seam = dir.join("clip.png.seam");
        write_clipboard_seam(&png_seam, &png_bytes()).unwrap();
        assert!(clipboard_apply_plan(ClipboardTool::Xclip, &png_seam)
            .unwrap()
            .starts_with("xclip -selection clipboard -t image/png -i < "));
        assert!(clipboard_apply_plan(ClipboardTool::Wl, &png_seam)
            .unwrap()
            .starts_with("wl-copy --type image/png < "));
        assert!(
            clipboard_apply_plan(ClipboardTool::Xsel, &png_seam).is_err(),
            "xsel cannot apply PNG"
        );

        // Missing/invalid seam: no plan is printed.
        assert!(clipboard_apply_plan(ClipboardTool::Xclip, &dir.join("missing")).is_err());
        let bad = dir.join("bad.seam");
        std::fs::write(&bad, [0xff, 0x00]).unwrap();
        assert!(clipboard_apply_plan(ClipboardTool::Xclip, &bad).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_input_is_bounded_and_regular_only() {
        let dir = temp_dir("read");
        let input = dir.join("intake");
        std::fs::write(&input, b"piped text").unwrap();
        assert_eq!(read_clipboard_input(Some(&input)).unwrap(), b"piped text");
        let big = dir.join("big");
        std::fs::write(&big, vec![b'a'; MAX_CLIPBOARD_FILE_BYTES as usize + 1]).unwrap();
        assert!(
            read_clipboard_input(Some(&big)).is_err(),
            "oversize refuses"
        );
        #[cfg(unix)]
        {
            let link = dir.join("link");
            std::os::unix::fs::symlink(&input, &link).unwrap();
            assert!(
                read_clipboard_input(Some(&link)).is_err(),
                "symlinked intake refuses"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
