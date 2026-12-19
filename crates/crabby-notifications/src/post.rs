//! Posting API suite apps use to deliver notifications into the
//! shared center. Two routes, same model rules (per-app prefs,
//! DND/focus, history):
//! - in-process: [`Poster`] wraps a borrowed [`Center`];
//! - cross-process: [`post_to_store`] load-post-save against the
//!   shared store file the GUI and `--serve-dbus` also use, so an
//!   app never needs the GUI running to post. The CLI `--post`
//!   flag is a thin wrapper for scripts/other lanes.
//!
//! Coalescing: a repost with the same app + group key + title
//! within [`COALESCE_WINDOW_SECS`] replaces the live item in
//! place instead of stacking duplicates (progress updates).
//! Honest limit: the store file is last-writer-wins; concurrent
//! posters can lose each other's post (no lock file yet).

use std::path::{Path, PathBuf};

use crate::model::{sanitize_text, Center, NewNotification, PostOutcome, MAX_TITLE_CHARS};
use crate::persist;

pub const COALESCE_WINDOW_SECS: i64 = 60;
pub const STORE_ENV: &str = "CRABBY_NOTIFICATIONS_STORE";

/// Default shared store: `$CRABBY_NOTIFICATIONS_STORE` (an
/// explicit path, honoured as given), else
/// `$XDG_DATA_HOME/crabby/notifications.crabby`, else
/// `~/.local/share/crabby/notifications.crabby`. XDG/HOME
/// bases must be absolute (relative XDG is invalid per
/// freedesktop); there is deliberately no cwd fallback, so
/// `None` means no usable base is known and callers must
/// ask for `--store` instead of writing into the cwd.
pub fn default_store_path() -> Option<PathBuf> {
    default_store_path_from(
        std::env::var_os(STORE_ENV).map(PathBuf::from),
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

/// Pure core of [`default_store_path`].
pub fn default_store_path_from(
    store_env: Option<PathBuf>,
    xdg_data_home: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(p) = store_env.filter(|p| !p.as_os_str().is_empty()) {
        return Some(p);
    }
    let absolute = |p: &PathBuf| p.is_absolute();
    if let Some(x) = xdg_data_home.filter(absolute) {
        return Some(x.join("crabby/notifications.crabby"));
    }
    home.filter(absolute)
        .map(|h| h.join(".local/share/crabby/notifications.crabby"))
}

/// Apply coalescing, then post. Shared by both routes.
pub fn post_coalescing(
    center: &mut Center,
    mut new: NewNotification,
    now_unix: i64,
) -> Result<PostOutcome, String> {
    if new.replaces_id.is_none() {
        if let Some(group) = &new.group_key {
            let app_id = sanitize_text(&new.app_id, 128, false);
            let group = sanitize_text(group, 128, false);
            let title = sanitize_text(&new.title, MAX_TITLE_CHARS, false);
            let hit = center.items().iter().find(|n| {
                n.app_id == app_id
                    && n.group_key.as_deref() == Some(group.as_str())
                    && n.title == title
                    && (0..=COALESCE_WINDOW_SECS).contains(&now_unix.saturating_sub(n.created_unix))
            });
            if let Some(existing) = hit {
                new.replaces_id = Some(existing.id);
            }
        }
    }
    center.post(new, now_unix)
}

/// In-process poster for an app that already holds the center.
pub struct Poster<'a> {
    center: &'a mut Center,
    app_id: String,
    app_name: String,
}

impl<'a> Poster<'a> {
    pub fn new(center: &'a mut Center, app_id: &str, app_name: &str) -> Self {
        Self {
            center,
            // Bounded at construction: a Poster cannot carry
            // megabyte/control-laden identity strings around.
            app_id: sanitize_text(app_id, 128, false),
            app_name: sanitize_text(app_name, 60, false),
        }
    }
    pub fn post(&mut self, title: &str, body: &str, now_unix: i64) -> Result<PostOutcome, String> {
        let new = NewNotification::new(&self.app_id, &self.app_name, title, body);
        post_coalescing(self.center, new, now_unix)
    }
    pub fn post_full(
        &mut self,
        mut new: NewNotification,
        now_unix: i64,
    ) -> Result<PostOutcome, String> {
        new.app_id = self.app_id.clone();
        new.app_name = self.app_name.clone();
        post_coalescing(self.center, new, now_unix)
    }
}

/// Cross-process post into the shared store (created if absent,
/// parent directories created). Returns the delivery outcome so
/// callers can tell banner/silent/suppressed apart.
/// Bounded fingerprint of the current store bytes (FNV-1a over
/// at most the store cap), for optimistic-concurrency retries.
/// `None` = absent/unreadable (load decides which).
fn store_fingerprint(store: &Path) -> Option<(u64, u64)> {
    use std::io::Read;
    // No-follow/non-blocking/regular only: fingerprinting a
    // fifo or symlink must not block or read through it.
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let flags = 0o400000 | 0o4000;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let flags = 0x0100 | 0x0004;
        options.custom_flags(flags);
    }
    let file = options.open(store).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(persist::MAX_STORE_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in &buf {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some((buf.len() as u64, hash))
}

pub fn post_to_store(
    store: &Path,
    new: NewNotification,
    now_unix: i64,
) -> Result<PostOutcome, String> {
    post_to_store_with_offset(store, new, now_unix, crate::schedule::discover_offset_min())
}

/// Like [`post_to_store`] with an explicit local UTC offset
/// (minutes) for quiet-hours/focus-schedule decisions.
pub fn post_to_store_with_offset(
    store: &Path,
    new: NewNotification,
    now_unix: i64,
    offset_min: i32,
) -> Result<PostOutcome, String> {
    // Optimistic concurrency: if another poster/GUI rewrote the
    // store between our load and save, reload and re-post on
    // top of their state instead of clobbering it. Bounded
    // retries; a tiny race window remains between the final
    // fingerprint check and the atomic rename (no lock file
    // yet — honest limit in the README).
    for _attempt in 0..3 {
        let before = store_fingerprint(store);
        // Corrupt/oversized store errors out (never clobbered);
        // only a genuinely absent store starts empty.
        let mut center = match persist::load(store) {
            Ok(center) => center,
            Err(e) if store.exists() => return Err(e),
            Err(_) => Center::default(),
        };
        center.set_clock_from_unix(now_unix, offset_min);
        let outcome = post_coalescing(&mut center, new.clone(), now_unix)?;
        if let Some(parent) = store.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create {}: {e}", parent.display()))?;
            }
        }
        if store_fingerprint(store) != before {
            continue; // someone else wrote; merge on retry
        }
        persist::save(&center, store)?;
        return Ok(outcome);
    }
    Err("notification store kept changing under concurrent posters; retry".into())
}

/// One-line machine-readable summary of a store, for `--summary`
/// and other lanes' health checks. Counts only, no bodies.
pub fn store_summary_line(store: &Path, now_unix: i64) -> Result<String, String> {
    store_summary_line_with_offset(store, now_unix, crate::schedule::discover_offset_min())
}

pub fn store_summary_line_with_offset(
    store: &Path,
    now_unix: i64,
    offset_min: i32,
) -> Result<String, String> {
    let mut center = match persist::load(store) {
        Ok(center) => center,
        Err(e) if store.exists() => return Err(e),
        Err(_) => Center::default(),
    };
    center.set_clock_from_unix(now_unix, offset_min);
    center.expire_due(now_unix);
    Ok(format!(
        "live={} unread={} snoozed={} critical={} history={} focus={}",
        center.items().len(),
        center.unread(now_unix),
        center.snoozed_count(now_unix),
        center.critical_count(),
        center.history().len(),
        center.effective_focus().tag()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FocusMode, Urgency};

    const NOW: i64 = 1_797_372_330;

    #[test]
    fn poster_posts_and_coalesces_progress_updates() {
        let mut center = Center::default();
        let mut poster = Poster::new(&mut center, "crabby-backup", "Crabby Backup");
        let first = poster
            .post_full(
                NewNotification::new("x", "y", "Backing up", "10%").group("job-1"),
                NOW,
            )
            .unwrap();
        let second = poster
            .post_full(
                NewNotification::new("x", "y", "Backing up", "90%").group("job-1"),
                NOW + 30,
            )
            .unwrap();
        assert_eq!(first.id, second.id);
        assert!(second.replaced);
        assert_eq!(poster.center.items().len(), 1);
        assert_eq!(poster.center.items()[0].body, "90%");
        // Outside the window it stacks again.
        let third = poster
            .post_full(
                NewNotification::new("x", "y", "Backing up", "done").group("job-1"),
                NOW + COALESCE_WINDOW_SECS + 120,
            )
            .unwrap();
        assert_ne!(third.id, first.id);
    }

    #[test]
    fn post_to_store_round_trips_and_respects_dnd() {
        let dir = std::env::temp_dir().join(format!("crabby-notify-post-{}", std::process::id()));
        let store = dir.join("nested/notifications.crabby");
        let out = post_to_store(
            &store,
            NewNotification::new("crabby-mail", "Crabby Mail", "New message", "hi"),
            NOW,
        )
        .unwrap();
        assert!(out.delivery.is_banner());
        // Turn DND on in the store; next normal post is silent,
        // critical still banners.
        let mut center = persist::load(&store).unwrap();
        center.focus = FocusMode::DoNotDisturb;
        persist::save(&center, &store).unwrap();
        let silent = post_to_store(
            &store,
            NewNotification::new("crabby-mail", "Crabby Mail", "Another", "hi"),
            NOW + 10,
        )
        .unwrap();
        assert!(!silent.delivery.is_banner());
        let crit = post_to_store(
            &store,
            NewNotification::new("crabby-store", "Crabby Store", "Security", "act")
                .urgency(Urgency::Critical),
            NOW + 20,
        )
        .unwrap();
        assert!(crit.delivery.is_banner());
        let line = store_summary_line(&store, NOW + 20).unwrap();
        assert!(line.contains("live=3"), "{line}");
        assert!(line.contains("focus=dnd"), "{line}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_store_path_absolute_bases_only_no_cwd() {
        assert_eq!(
            default_store_path_from(
                Some(PathBuf::from("/tmp/crabby-notify-env.crabby")),
                None,
                None
            ),
            Some(PathBuf::from("/tmp/crabby-notify-env.crabby"))
        );
        assert_eq!(
            default_store_path_from(None, Some(PathBuf::from("/xdg-data")), None),
            Some(PathBuf::from("/xdg-data/crabby/notifications.crabby"))
        );
        // Relative XDG ignored; absolute HOME used.
        assert_eq!(
            default_store_path_from(
                None,
                Some(PathBuf::from("relative")),
                Some(PathBuf::from("/home/u"))
            ),
            Some(PathBuf::from(
                "/home/u/.local/share/crabby/notifications.crabby"
            ))
        );
        // No absolute base: None, never a cwd-relative path.
        assert_eq!(
            default_store_path_from(
                None,
                Some(PathBuf::from("relative")),
                Some(PathBuf::from("also-relative"))
            ),
            None
        );
        assert_eq!(default_store_path_from(None, None, None), None);
    }
}
