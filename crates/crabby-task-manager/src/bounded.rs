//! Leap-4 bounded-input discipline for Task Manager.
//!
//! Every byte this crate reads from disk or `/proc` is
//! untrusted: a process controls its own argv/comm, a startup
//! folder or prefs/history file can be planted or corrupted,
//! and a path checked with `metadata()` can be swapped for a
//! FIFO before `File::open` (which would then block forever).
//! The helpers here are the single funnel for those reads:
//!
//! - [`read_capped`] opens with `O_NONBLOCK` on Unix so a
//!   swapped-in FIFO/device cannot hang the sampler or the
//!   prefs load, then `fstat`s the *opened* handle (not the
//!   path) and refuses non-regular files, then reads at most
//!   `cap + 1` bytes so growth after the check is caught.
//!   Symlinks are followed deliberately: prefs/history/startup
//!   entries are the user's own files and a symlinked config
//!   (dotfiles) or autostart entry is legitimate; the atomic
//!   writers replace a destination symlink itself rather than
//!   writing through it. What is *not* trusted is the file
//!   type, size, or contents.
//! - [`truncate_chars`] bounds hostile strings (comm, argv,
//!   usernames, startup fields, agent inputs, audit details)
//!   on a char boundary with an explicit `…` marker, so a
//!   truncated value never looks complete.
//! - [`redact_cmdline`] masks credential-shaped argv values
//!   before a command line is displayed, exported, searched
//!   or handed to an agent. It is a heuristic, not a proof:
//!   a secret passed positionally with no recognisable key
//!   name still shows. The grant/audit gating in `agent.rs`
//!   remains the primary control; redaction is defence in
//!   depth for the common `--token=…` shapes.

use std::path::Path;

/// Largest `/proc` system file read whole (`/proc/stat` with
/// thousands of cores is the biggest; real files are KiBs).
pub const MAX_PROC_SYSTEM_BYTES: u64 = 1024 * 1024;
/// Largest per-process `/proc/<pid>/{stat,status,io}` read.
pub const MAX_PROC_ENTRY_BYTES: u64 = 64 * 1024;
/// Largest `/proc/<pid>/cmdline` read. argv can legally be
/// megabytes; the display cap below is far smaller, and
/// reading more only to truncate it wastes the sampler's
/// 1-second budget on a hostile process.
pub const MAX_CMDLINE_BYTES: u64 = 64 * 1024;
/// Largest `/etc/passwd` read (usernames only are kept).
pub const MAX_PASSWD_BYTES: u64 = 4 * 1024 * 1024;
/// Processes kept from one `/proc` scan. Far above any real
/// desktop; a fork-bombed or hostile `/proc` cannot make the
/// snapshot (and every per-row allocation after it) unbounded.
pub const MAX_PROCESSES: usize = 16_384;
/// Directory items examined in one `/proc` scan, so a `/proc`
/// full of non-pid entries cannot stall the sampler either.
pub const MAX_PROC_DIR_ITEMS: usize = 65_536;
/// Open-fd entries counted per process. The count saturates
/// at this cap (documented in the README) rather than
/// iterating a million-entry fd directory every second.
pub const MAX_FD_COUNT: u32 = 65_536;
/// Aggregate bytes read across one whole `/proc` process
/// scan. Per-file caps alone still allow
/// `MAX_PROCESSES × (stat+status+io+cmdline)` ≈ gigabytes of
/// churn per sample; once the budget is spent, remaining
/// processes are listed from `stat` alone (cmdline/io/fd
/// degrade to unavailable) instead of being dropped.
pub const MAX_SCAN_BYTES: u64 = 64 * 1024 * 1024;

/// Display/storage caps for hostile strings.
pub const MAX_NAME_CHARS: usize = 256;
pub const MAX_USER_CHARS: usize = 256;
pub const MAX_CMDLINE_CHARS: usize = 4_096;
pub const MAX_ARG_CHARS: usize = 1_024;
pub const MAX_ARGS: usize = 256;

/// Read at most `cap` bytes of the regular file at `path`,
/// race-safely (see module docs). Oversize is an error,
/// never a silent truncation the caller might parse as whole.
pub fn read_capped(path: &Path, cap: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK: opening a FIFO read-only otherwise
        // blocks until a writer appears. std exposes no
        // constant and there is no libc dependency (pure-Rust
        // policy), so spell the per-OS values out, matching
        // the archive crate's convention.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        opts.custom_flags(0o4000);
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        opts.custom_flags(0x0004);
    }
    let file = opts
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    // fstat the handle we actually opened: a path swap
    // between any earlier check and this open cannot smuggle
    // in a FIFO/device/socket.
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if meta.len() > cap {
        return Err(format!(
            "{} is {} bytes, over the {cap}-byte limit",
            path.display(),
            meta.len()
        ));
    }
    let mut bytes = Vec::new();
    file.take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() as u64 > cap {
        return Err(format!("{} grew past the {cap}-byte limit", path.display()));
    }
    Ok(bytes)
}

/// [`read_capped`] as UTF-8 text. Invalid UTF-8 is an error
/// (callers that want lossy text read bytes themselves).
pub fn read_capped_text(path: &Path, cap: u64) -> Result<String, String> {
    let bytes = read_capped(path, cap)?;
    String::from_utf8(bytes).map_err(|_| format!("{} is not valid UTF-8 text", path.display()))
}

/// Bound `s` to `max_chars` characters, appending `…` when
/// anything was cut so truncation is visible, never silent.
pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// Key names whose values are credentials wherever they
/// appear as `--key=value`, `--key value`, `key=value` or
/// `KEY=value`. Matched case-insensitively as a substring of
/// the key, so `api-token`, `client_secret`, `DB_PASSWORD`
/// all hit.
const SECRET_KEY_MARKERS: &[&str] = &[
    "token",
    "password",
    "passwd",
    "secret",
    "api-key",
    "apikey",
    "api_key",
    "access-key",
    "access_key",
    "private-key",
    "private_key",
    "credential",
    "auth",
    "authorization",
    "bearer",
    "session",
    "cookie",
];

fn key_is_secret(key: &str) -> bool {
    let key = key.trim_start_matches('-').to_ascii_lowercase();
    // `author`/`authority` contain "auth" but are not
    // credentials; require the marker to be a whole
    // `-`/`_`-separated segment or the whole key.
    key.split(['-', '_'])
        .any(|segment| SECRET_KEY_MARKERS.contains(&segment))
        || SECRET_KEY_MARKERS.contains(&key.as_str())
}

/// Mask credential-shaped values in a space-joined command
/// line. Handles `--key=value`, `--key value`, `KEY=value`,
/// `Authorization: Bearer …` / bare `Bearer …`, and URL
/// userinfo (`scheme://user:pass@host`). The key itself is
/// kept so the shape of the invocation stays recognisable;
/// only the value becomes `•••`.
pub fn redact_cmdline(cmdline: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut mask_next = false;
    for token in cmdline.split(' ') {
        if token.is_empty() {
            continue;
        }
        if mask_next {
            // `Authorization: Bearer <token>`: the scheme word
            // is not the credential — swallow it and keep
            // masking so the token after it is what is hidden.
            let lower = token.to_ascii_lowercase();
            if lower == "bearer" || lower == "basic" {
                continue;
            }
            out.push("•••".to_string());
            mask_next = false;
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if lower == "bearer" || lower == "authorization:" || lower == "authorization" {
            out.push(token.to_string());
            mask_next = true;
            continue;
        }
        if let Some((key, value)) = token.split_once('=') {
            if key_is_secret(key) {
                out.push(format!("{key}=•••"));
                // `--authorization=Bearer <token>`: the scheme
                // word was the value; the credential follows.
                let value = value.to_ascii_lowercase();
                if value == "bearer" || value == "basic" {
                    mask_next = true;
                }
                continue;
            }
        }
        // `Authorization:Bearer` / `token:value` colon form.
        if let Some((key, value)) = token.split_once(':') {
            if !key.contains('/') && key_is_secret(key) {
                out.push(format!("{key}:•••"));
                let value = value.to_ascii_lowercase();
                if value == "bearer" || value == "basic" {
                    mask_next = true;
                }
                continue;
            }
        }
        // `--token value` / `-password value`: a bare
        // secret-named flag masks the following token.
        if token.starts_with('-') && key_is_secret(token) {
            out.push(token.to_string());
            mask_next = true;
            continue;
        }
        out.push(redact_url_userinfo(token));
    }
    out.join(" ")
}

/// `scheme://user:pass@host/path` → `scheme://user:•••@host/path`.
fn redact_url_userinfo(token: &str) -> String {
    let Some((scheme, rest)) = token.split_once("://") else {
        return token.to_string();
    };
    let Some((userinfo, host)) = rest.split_once('@') else {
        return token.to_string();
    };
    match userinfo.split_once(':') {
        Some((user, _pass)) => format!("{scheme}://{user}:•••@{host}"),
        None => token.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_marks_the_cut_on_a_char_boundary() {
        assert_eq!(truncate_chars("héllo", 5), "héllo");
        assert_eq!(truncate_chars("héllo wörld", 5), "héllo…");
        assert_eq!(truncate_chars("", 0), "");
        assert_eq!(truncate_chars("x", 0), "…");
    }

    #[test]
    fn redacts_common_credential_shapes() {
        assert_eq!(
            redact_cmdline("app --token=abc123 --verbose"),
            "app --token=••• --verbose"
        );
        assert_eq!(
            redact_cmdline("app --api-key abc123 run"),
            "app --api-key ••• run"
        );
        assert_eq!(
            redact_cmdline("env DB_PASSWORD=hunter2 app"),
            "env DB_PASSWORD=••• app"
        );
        assert_eq!(
            redact_cmdline("curl -H Authorization: Bearer xyz https://x.test"),
            "curl -H Authorization: ••• https://x.test"
        );
        assert_eq!(
            redact_cmdline("git clone https://user:p4ss@host/repo.git"),
            "git clone https://user:•••@host/repo.git"
        );
        // Non-credentials survive untouched.
        assert_eq!(
            redact_cmdline("app --author=ada --output=/tmp/x"),
            "app --author=ada --output=/tmp/x"
        );
        assert_eq!(redact_cmdline(""), "");
    }

    #[cfg(unix)]
    #[test]
    fn read_capped_refuses_fifo_without_blocking_and_oversize() {
        let dir = std::env::temp_dir().join(format!("crabby-tm-bounded-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("fifo");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        // Would hang forever on a blocking open.
        assert!(read_capped(&fifo, 1024).is_err());
        let big = dir.join("big");
        std::fs::write(&big, vec![b'x'; 2048]).unwrap();
        assert!(read_capped(&big, 1024).is_err());
        assert_eq!(read_capped(&big, 4096).unwrap().len(), 2048);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
