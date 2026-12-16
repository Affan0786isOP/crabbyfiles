//! Update UI: background check/download, prompts, restart-to-apply.
//!
//! The cryptographic and staging logic lives in
//! `crabby_core::update`; this module is only presentation and
//! threading. Honest current state: no update server or release
//! signing key exists yet (`UPDATE_PUBLIC_KEY` is `None`, the
//! manifest URL setting is blank), so checks report exactly that
//! instead of spinning or pretending. Developers can configure
//! their own signed manifest via Settings → About or, in debug
//! builds only, the `CRABBY_UPDATE_URL` / `CRABBY_UPDATE_PUBKEY`
//! environment overrides. In release builds the environment
//! overrides are inert: a pinned key that an env var can replace
//! is not pinned. See `docs/UPDATES.md`.

use crate::settings;
use crate::*;
use crabby_core::update::{
    check_for_update, current_platform_id, download_and_stage, hex_decode as update_hex_decode,
    UpdateCheck, UPDATE_MANIFEST_URL, UPDATE_PUBLIC_KEY,
};
use std::sync::mpsc::{Receiver, Sender};

pub(crate) enum UpdateMsg {
    Checked(Result<UpdateCheck, String>),
    Downloaded(Result<String, String>),
}

/// An available update waiting for the user's decision.
pub(crate) struct UpdateDlg {
    pub version: String,
    pub notes: String,
    pub published: String,
    pub size: u64,
    /// Manifest + artifact kept for the download step.
    pub manifest: crabby_core::Manifest,
    pub artifact: crabby_core::Artifact,
}

pub(crate) struct UpdateUi {
    /// Human-readable state for Settings → About / status bar.
    pub status: String,
    pub busy: bool,
    pub rx: Option<Receiver<UpdateMsg>>,
    pub dialog: Option<UpdateDlg>,
    /// Version staged and waiting for restart, if any.
    pub staged_version: Option<String>,
    /// Show the "restart to update" prompt.
    pub restart_prompt: bool,
}

impl UpdateUi {
    pub(crate) fn new() -> Self {
        // Only a stage that re-verifies against the pinned key
        // (signed envelope persisted beside the artifact,
        // newer than the running version, this platform) is
        // shown as pending; an unsigned/forged stage is
        // discarded by the core check, never offered.
        let staged = update_key().and_then(|key| {
            let current = crabby_core::Version::parse(env!("CARGO_PKG_VERSION"))?;
            crabby_core::pending_staged(
                &settings::update_stage_dir(),
                &key,
                &current,
                &current_platform_id(),
            )
        });
        Self {
            status: match &staged {
                Some(s) => crate::i18n::tf("update.downloaded", &[("version", &s.version)]),
                None if configured().is_none() => crate::i18n::t("update.no_server"),
                None => crate::i18n::t("update.not_checked"),
            },
            busy: false,
            rx: None,
            dialog: None,
            staged_version: staged.map(|s| s.version),
            restart_prompt: false,
        }
    }
}

/// Pure update-config resolution, split out for testing.
///
/// Trust rules:
/// - `allow_env_overrides` is true only in debug builds. In release
///   builds `CRABBY_UPDATE_URL` / `CRABBY_UPDATE_PUBKEY` are inert,
///   so a launcher/shortcut/parent process cannot repoint update
///   trust to its own key and server.
/// - A pinned key (`UPDATE_PUBLIC_KEY = Some(..)`) always wins over
///   an env key, even in debug builds.
/// - The Settings manifest URL is user-typed configuration and
///   stays honored; a URL alone is never trusted without the key.
pub(crate) fn resolve_update_config(
    settings_url: &str,
    env_url: Option<&str>,
    env_pubkey_hex: Option<&str>,
    pinned_url: &str,
    pinned_key: Option<[u8; 32]>,
    allow_env_overrides: bool,
) -> Option<(String, [u8; 32])> {
    let url = (allow_env_overrides)
        .then(|| env_url.map(str::trim).filter(|s| !s.is_empty()))
        .flatten()
        .map(str::to_string)
        .or_else(|| {
            let s = settings_url.trim();
            (!s.is_empty()).then(|| s.to_string())
        })
        .or_else(|| (!pinned_url.is_empty()).then(|| pinned_url.to_string()))?;
    let env_key = (allow_env_overrides && pinned_key.is_none())
        .then(|| env_pubkey_hex)
        .flatten()
        .and_then(update_hex_decode)
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok());
    let key = pinned_key.or(env_key)?;
    Some((url, key))
}

/// Resolved update configuration: manifest URL + pinned key.
/// `None` is the shipped, honest state (no server/key yet).
pub(crate) fn configured_with(settings_url: &str) -> Option<(String, [u8; 32])> {
    resolve_update_config(
        settings_url,
        std::env::var("CRABBY_UPDATE_URL").ok().as_deref(),
        std::env::var("CRABBY_UPDATE_PUBKEY").ok().as_deref(),
        UPDATE_MANIFEST_URL,
        UPDATE_PUBLIC_KEY,
        cfg!(debug_assertions),
    )
}

fn configured() -> Option<(String, [u8; 32])> {
    configured_with("")
}

/// The update signing key alone (no URL required): pinned key
/// wins; debug builds may use the env key. Used to re-verify a
/// staged update at startup/restart, where no manifest fetch
/// is involved. `None` (the shipped state) means no staged
/// update can ever apply.
fn update_key() -> Option<[u8; 32]> {
    if let Some(key) = UPDATE_PUBLIC_KEY {
        return Some(key);
    }
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("CRABBY_UPDATE_PUBKEY")
        .ok()
        .and_then(|hex| update_hex_decode(&hex))
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
}

fn apply_staged_verified(
    stage_dir: &std::path::Path,
    exe: &std::path::Path,
) -> Result<Option<String>, crabby_core::UpdateError> {
    let Some(key) = update_key() else {
        // No pinned key: a staged update cannot re-verify, so
        // it must not apply (discard rather than retry forever).
        crabby_core::discard_staged(stage_dir);
        return Ok(None);
    };
    let Some(current) = crabby_core::Version::parse(env!("CARGO_PKG_VERSION")) else {
        return Ok(None);
    };
    crabby_core::apply_staged_update(stage_dir, exe, &key, &current, &current_platform_id())
}

impl App {
    /// Start a background update check. `manual` checks surface the
    /// result in the status bar / dialog; automatic (startup) checks
    /// only interrupt when an update is actually available.
    pub(crate) fn check_for_updates(&mut self, manual: bool) {
        if self.update.busy {
            return;
        }
        let Some((url, key)) = configured_with(&self.settings.update_manifest_url) else {
            self.update.status = crate::i18n::t("update.no_server");
            if manual {
                self.tab().status = self.update.status.clone();
            }
            return;
        };
        let current = match crabby_core::Version::parse(env!("CARGO_PKG_VERSION")) {
            Some(v) => v,
            None => return,
        };
        self.update.busy = true;
        self.update.status = crate::i18n::t("update.checking");
        let (tx, rx): (Sender<UpdateMsg>, Receiver<UpdateMsg>) = std::sync::mpsc::channel();
        self.update.rx = Some(rx);
        std::thread::spawn(move || {
            let client = crabby_core::HttpClient::default();
            let result = check_for_update(&client, &url, &current, &key, &current_platform_id())
                .map_err(|e| e.to_string());
            let _ = tx.send(UpdateMsg::Checked(result));
        });
        let _ = manual;
    }

    fn download_update(&mut self) {
        let Some(dlg) = &self.update.dialog else {
            return;
        };
        let manifest = dlg.manifest.clone();
        let artifact = dlg.artifact.clone();
        self.update.dialog = None;
        self.update.busy = true;
        self.update.status =
            crate::i18n::tf("update.downloading", &[("version", &manifest.version.raw)]);
        self.tab().status = self.update.status.clone();
        let stage_dir = settings::update_stage_dir();
        let (tx, rx): (Sender<UpdateMsg>, Receiver<UpdateMsg>) = std::sync::mpsc::channel();
        self.update.rx = Some(rx);
        std::thread::spawn(move || {
            let client = crabby_core::HttpClient::default();
            let result = download_and_stage(&client, &manifest, &artifact, &stage_dir)
                .map(|staged| staged.version)
                .map_err(|e| e.to_string());
            let _ = tx.send(UpdateMsg::Downloaded(result));
        });
    }

    /// Drain background update results; true when a redraw is due.
    pub(crate) fn poll_update(&mut self) -> bool {
        let Some(rx) = &self.update.rx else {
            return false;
        };
        let Ok(msg) = rx.try_recv() else {
            return false;
        };
        self.update.rx = None;
        self.update.busy = false;
        match msg {
            UpdateMsg::Checked(Ok(UpdateCheck::UpToDate { current, .. })) => {
                self.update.status =
                    crate::i18n::tf("update.up_to_date", &[("version", &current.to_string())]);
                self.tab().status = self.update.status.clone();
            }
            UpdateMsg::Checked(Ok(UpdateCheck::Available { manifest, artifact })) => {
                self.update.status = crate::i18n::tf(
                    "update.available_status",
                    &[("version", &manifest.version.raw)],
                );
                self.update.dialog = Some(UpdateDlg {
                    version: manifest.version.raw.clone(),
                    notes: manifest.notes.clone(),
                    published: manifest.published.clone(),
                    size: artifact.size,
                    manifest,
                    artifact,
                });
            }
            UpdateMsg::Checked(Ok(UpdateCheck::NoArtifactForPlatform { version, platform })) => {
                self.update.status = crate::i18n::tf(
                    "update.no_build",
                    &[("version", &version.to_string()), ("platform", &platform)],
                );
                self.tab().status = self.update.status.clone();
            }
            UpdateMsg::Checked(Err(e)) => {
                self.update.status = e;
                self.tab().status = self.update.status.clone();
            }
            UpdateMsg::Downloaded(Ok(version)) => {
                self.update.staged_version = Some(version.clone());
                self.update.status = crate::i18n::tf("update.downloaded", &[("version", &version)]);
                self.tab().status = self.update.status.clone();
                self.update.restart_prompt = true;
            }
            UpdateMsg::Downloaded(Err(e)) => {
                self.update.status = e;
                self.tab().status = self.update.status.clone();
            }
        }
        true
    }

    /// Apply the staged update and re-execute. Only returns on
    /// failure (status line explains); on success this process is
    /// replaced by the new binary.
    pub(crate) fn restart_to_update(&mut self) {
        let stage_dir = settings::update_stage_dir();
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(e) => {
                self.tab().status =
                    crate::i18n::tf("update.cannot_locate", &[("error", &e.to_string())]);
                return;
            }
        };
        match apply_staged_verified(&stage_dir, &exe) {
            Ok(Some(version)) => {
                self.update.staged_version = None;
                self.update.restart_prompt = false;
                // Clean-exit marker: the re-exec is a fresh start,
                // not a crash, so don't offer session restore.
                crate::crash::mark_clean_exit(&settings::session_path());
                eprintln!("crabbyfiles: updated to {version}, restarting");
                reexec(&exe);
                // reexec only returns on failure.
                self.tab().status =
                    crate::i18n::tf("update.updated_restart", &[("version", &version)]);
            }
            Ok(None) => {
                self.update.restart_prompt = false;
                self.tab().status = crate::i18n::t("update.no_staged");
            }
            Err(e) => {
                self.update.status = e.to_string();
                self.tab().status = self.update.status.clone();
            }
        }
    }

    fn update_rect(w: f32, h: f32) -> Rect {
        let bw = 540.0f32.min(w - 32.0);
        let bh = 300.0;
        Rect::new((w - bw) / 2.0, (h - bh) / 2.0, bw, bh)
    }

    pub(crate) fn draw_update_dialog(&self, p: &mut Painter, text: &TextRenderer, w: f32, h: f32) {
        let t = &self.theme;
        if let Some(dlg) = &self.update.dialog {
            p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::from_argb_u32(0x6600_0000));
            let r = Self::update_rect(w, h);
            p.shadow(
                r,
                16.0,
                Point::new(0.0, 10.0),
                32.0,
                Color::from_argb_u32(0x5500_0000),
            );
            p.rounded_rect(r, 16.0, t.dialog_surface());
            p.border(r, 16.0, 1.0, t.border);
            text.draw(
                p,
                &crate::i18n::tf("update.available_title", &[("version", &dlg.version)]),
                r.left() + 24.0,
                r.top() + 44.0,
                17.0,
                t.text,
            );
            let mut lines = vec![crate::i18n::tf(
                "update.have_size",
                &[
                    ("version", env!("CARGO_PKG_VERSION")),
                    ("size", &crate::i18n::fmt_size(dlg.size)),
                ],
            )];
            if !dlg.published.is_empty() {
                lines.push(crate::i18n::tf(
                    "update.published",
                    &[("date", &dlg.published)],
                ));
            }
            lines.push(crate::i18n::t("update.verified_manifest"));
            if !dlg.notes.is_empty() {
                lines.push(String::new());
                for note in dlg.notes.lines().take(4) {
                    lines.push(note.to_string());
                }
            }
            for (i, line) in lines.iter().enumerate() {
                text.draw(
                    p,
                    &text.fit(line, 13.0, r.width() - 48.0),
                    r.left() + 24.0,
                    r.top() + 76.0 + i as f32 * 24.0,
                    13.0,
                    t.text_muted,
                );
            }
            let later = Rect::new(r.left() + 24.0, r.bottom() - 60.0, 110.0, 40.0);
            let download = Rect::new(r.right() - 224.0, r.bottom() - 60.0, 200.0, 40.0);
            self.draw_segment(p, text, later, &crate::i18n::t("update.later"), false);
            self.draw_segment(p, text, download, &crate::i18n::t("update.download"), true);
            return;
        }
        if self.update.restart_prompt {
            p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::from_argb_u32(0x6600_0000));
            let r = Self::update_rect(w, h);
            p.shadow(
                r,
                16.0,
                Point::new(0.0, 10.0),
                32.0,
                Color::from_argb_u32(0x5500_0000),
            );
            p.rounded_rect(r, 16.0, t.dialog_surface());
            p.border(r, 16.0, 1.0, t.border);
            let version = self.update.staged_version.clone().unwrap_or_default();
            text.draw(
                p,
                &crate::i18n::tf("update.ready_title", &[("version", &version)]),
                r.left() + 24.0,
                r.top() + 44.0,
                17.0,
                t.text,
            );
            let lines = [
                crate::i18n::t("update.ready_line1"),
                crate::i18n::t("update.ready_line2"),
                crate::i18n::t("update.ready_line3"),
            ];
            for (i, line) in lines.iter().enumerate() {
                text.draw(
                    p,
                    &line,
                    r.left() + 24.0,
                    r.top() + 76.0 + i as f32 * 24.0,
                    13.0,
                    t.text_muted,
                );
            }
            let later = Rect::new(r.left() + 24.0, r.bottom() - 60.0, 150.0, 40.0);
            let restart = Rect::new(r.right() - 204.0, r.bottom() - 60.0, 180.0, 40.0);
            self.draw_segment(p, text, later, &crate::i18n::t("update.next_start"), false);
            self.draw_segment(
                p,
                text,
                restart,
                &crate::i18n::t("update.restart_now"),
                true,
            );
        }
    }

    pub(crate) fn update_dialog_key(&mut self, key: Key) -> bool {
        if self.update.dialog.is_some() {
            match key {
                Key::Enter => self.download_update(),
                Key::Escape => {
                    self.update.dialog = None;
                    self.tab().status = crate::i18n::t("update.postponed");
                }
                _ => {}
            }
            return true;
        }
        if self.update.restart_prompt {
            match key {
                Key::Enter => self.restart_to_update(),
                Key::Escape => self.update.restart_prompt = false,
                _ => {}
            }
            return true;
        }
        false
    }

    pub(crate) fn update_dialog_click(&mut self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let r = Self::update_rect(w, h);
        let pt = Point::new(x, y);
        if self.update.dialog.is_some() {
            let later = Rect::new(r.left() + 24.0, r.bottom() - 60.0, 110.0, 40.0);
            let download = Rect::new(r.right() - 224.0, r.bottom() - 60.0, 200.0, 40.0);
            if download.contains(pt) {
                self.download_update();
            } else if later.contains(pt) {
                self.update.dialog = None;
                self.tab().status = crate::i18n::t("update.postponed");
            }
            return true;
        }
        if self.update.restart_prompt {
            let later = Rect::new(r.left() + 24.0, r.bottom() - 60.0, 150.0, 40.0);
            let restart = Rect::new(r.right() - 204.0, r.bottom() - 60.0, 180.0, 40.0);
            if restart.contains(pt) {
                self.restart_to_update();
            } else if later.contains(pt) {
                self.update.restart_prompt = false;
            }
            return true;
        }
        false
    }
}

/// Replace this process with the (new) executable. Returns only on
/// failure. The `CRABBY_UPDATE_APPLIED` guard stops a staged-update
/// loop if the new binary somehow still sees a stage marker.
fn reexec(exe: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = std::process::Command::new(exe)
            .args(std::env::args_os().skip(1))
            .env("CRABBY_UPDATE_APPLIED", "1")
            .exec();
        eprintln!("crabbyfiles: re-exec failed: {err}");
    }
    #[cfg(not(unix))]
    {
        match std::process::Command::new(exe)
            .args(std::env::args_os().skip(1))
            .env("CRABBY_UPDATE_APPLIED", "1")
            .spawn()
        {
            Ok(_) => std::process::exit(0),
            Err(e) => eprintln!("crabbyfiles: restart spawn failed: {e}"),
        }
    }
}

/// Startup hook, called before the window opens: clean up the
/// previous binary and apply any staged update (then re-exec).
/// Returns a status line to show when something happened.
pub(crate) fn apply_staged_at_startup() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    crabby_core::cleanup_old_exe(&exe);
    if std::env::var_os("CRABBY_UPDATE_APPLIED").is_some() {
        return None;
    }
    match apply_staged_verified(&settings::update_stage_dir(), &exe) {
        Ok(Some(version)) => {
            eprintln!("crabbyfiles: applied staged update {version}, restarting");
            reexec(&exe);
            Some(crate::i18n::tf(
                "update.updated_restart",
                &[("version", &version)],
            ))
        }
        Ok(None) => None,
        Err(e) => Some(crate::i18n::tf(
            "update.staged_failed",
            &[("error", &e.to_string())],
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_key(byte: u8) -> String {
        format!("{byte:02x}").repeat(32)
    }

    #[test]
    fn env_overrides_inert_in_release() {
        // Release (allow_env_overrides = false): env key+URL ignored
        // entirely; with nothing pinned there is no configuration.
        assert_eq!(
            resolve_update_config(
                "",
                Some("https://evil.example/manifest.json"),
                Some(&hex_key(0xAA)),
                "",
                None,
                false,
            ),
            None
        );
        // Release with a pinned key: pinned key + pinned URL win.
        let pinned = [7u8; 32];
        assert_eq!(
            resolve_update_config(
                "",
                Some("https://evil.example/manifest.json"),
                Some(&hex_key(0xAA)),
                "https://updates.example/manifest.json",
                Some(pinned),
                false,
            ),
            Some(("https://updates.example/manifest.json".to_string(), pinned))
        );
    }

    #[test]
    fn pinned_key_wins_even_in_debug() {
        let pinned = [7u8; 32];
        let (_, key) = resolve_update_config(
            "",
            Some("https://dev.example/manifest.json"),
            Some(&hex_key(0xAA)),
            "",
            Some(pinned),
            true,
        )
        .unwrap();
        assert_eq!(key, pinned);
    }

    #[test]
    fn debug_env_overrides_still_work_unpinned() {
        let (url, key) = resolve_update_config(
            "",
            Some("https://dev.example/manifest.json"),
            Some(&hex_key(0xAA)),
            "",
            None,
            true,
        )
        .unwrap();
        assert_eq!(url, "https://dev.example/manifest.json");
        assert_eq!(key, [0xAA; 32]);
        // Settings URL honored in release when a key is pinned.
        let pinned = [7u8; 32];
        let (url, _) = resolve_update_config(
            "https://mirror.example/manifest.json",
            None,
            None,
            "",
            Some(pinned),
            false,
        )
        .unwrap();
        assert_eq!(url, "https://mirror.example/manifest.json");
    }
}
