//! Semantic agent API: a UI-free facade over tabs, history,
//! bookmarks, downloads and privacy settings for agents and
//! automation, following the suite pattern (crabby-clock /
//! crabby-clipboard): explicit permissions, confirmation for
//! state-changing control actions, and an audit entry for every
//! control attempt and every sensitive read, allowed or refused.
//!
//! Privacy: browsing history is the sensitive surface here.
//! Reading it (search, top sites) needs the separate
//! `can_read_history` permission and is always audited; the
//! default grant cannot see history at all. Erasing history or
//! browsing data always requires explicit confirmation, even
//! when the host disabled confirmation for ordinary control
//! actions. Privacy settings are read-only through this API:
//! weakening tracking protection or HTTPS-only mode is a
//! permission-changing act and is never delegable to an agent.
//!
//! Honest limits: opening or navigating a tab records the
//! address in the session; rendering happens in the GUI (the
//! facade does not fetch or render pages). `start_download`
//! is real: it fetches through the engine (32 MiB cap) and
//! saves atomically to the Downloads folder, always with
//! explicit confirmation. Agent downloads are public
//! http/https only: `file:`/`data:` and loopback/private/
//! link-local hosts are refused even with confirmation, so
//! an agent call can never copy a local file (e.g. a private
//! key) into Downloads or reach an internal service; the
//! GUI's user-initiated file downloads are unaffected. There is no bookmark import (bulk
//! state replacement), and no way to read cookie/cache/storage
//! contents (counts only; values are never exposed).
//! Library facade only, not a network service or MCP endpoint;
//! see README.

use crate::library::{Bookmark, Bookmarks, Download, Downloads, History, HistoryEntry};
use crate::session::{LoadState, NavEntry, Session};
use crate::tools::{apply_clear, ClearReport, ClearSelection, DataStores, PrivacySettings};
use crate::url::{parse_address, Address};

/// Cap on rows returned by one read, so a single call cannot
/// dump an entire history/bookmark/download list.
pub const MAX_RESULTS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    /// Tabs, bookmarks, downloads, privacy settings.
    pub can_read: bool,
    /// Browsing history. Separate from `can_read` on purpose;
    /// every history read is audited.
    pub can_read_history: bool,
    pub can_control: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_read_history: false,
            can_control: false,
            require_confirmation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub at_unix: i64,
    pub action: String,
    pub detail: String,
    pub ok: bool,
    pub undo_note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub requires_confirmation: bool,
    pub reason: String,
}

/// What an agent sees of a tab. `load_state` is `"ready"`
/// (internal page or loaded), `"no_engine"` (external URL
/// recorded in the session; the GUI renders it) or `"blocked"`
/// (address refused).
#[derive(Clone, Debug, PartialEq)]
pub struct TabView {
    pub index: usize,
    pub id: u64,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub active: bool,
    pub load_state: &'static str,
}

pub struct AgentApi {
    pub session: Session,
    pub history: History,
    pub bookmarks: Bookmarks,
    pub downloads: Downloads,
    pub privacy: PrivacySettings,
    pub stores: DataStores,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(
        session: Session,
        history: History,
        bookmarks: Bookmarks,
        downloads: Downloads,
        privacy: PrivacySettings,
        permissions: AgentPermissions,
    ) -> Self {
        Self {
            session,
            history,
            bookmarks,
            downloads,
            privacy,
            stores: DataStores::default(),
            permissions,
            audit: Vec::new(),
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
            undo_note: undo.to_string(),
        });
    }

    fn read_gate(&self) -> Result<(), String> {
        if self.permissions.can_read {
            Ok(())
        } else {
            Err("permission denied: agent may not read the browser".into())
        }
    }

    fn tab_view(&self, index: usize) -> TabView {
        let tab = &self.session.tabs()[index];
        TabView {
            index,
            id: tab.id,
            url: tab.current.url.clone(),
            title: tab.title().to_string(),
            pinned: tab.pinned,
            active: index == self.session.active_index(),
            load_state: match tab.load_state {
                LoadState::Ready => "ready",
                LoadState::NoEngine => "no_engine",
                LoadState::Blocked => "blocked",
            },
        }
    }

    pub fn list_tabs(&self) -> Result<Vec<TabView>, String> {
        self.read_gate()?;
        Ok((0..self.session.tabs().len())
            .map(|i| self.tab_view(i))
            .collect())
    }

    pub fn list_bookmarks(&self, query: &str) -> Result<Vec<Bookmark>, String> {
        self.read_gate()?;
        Ok(self
            .bookmarks
            .search(query)
            .into_iter()
            .take(MAX_RESULTS)
            .cloned()
            .collect())
    }

    pub fn list_downloads(&self) -> Result<Vec<Download>, String> {
        self.read_gate()?;
        Ok(self
            .downloads
            .items()
            .iter()
            .take(MAX_RESULTS)
            .cloned()
            .collect())
    }

    /// Privacy settings are visible but never agent-writable.
    pub fn privacy_settings(&self) -> Result<PrivacySettings, String> {
        self.read_gate()?;
        Ok(self.privacy.clone())
    }

    /// Search browsing history. Sensitive: needs
    /// `can_read_history` and is audited either way. The audit
    /// detail records the query and hit count, not the URLs
    /// returned.
    pub fn search_history(&mut self, query: &str, now: i64) -> Result<Vec<HistoryEntry>, String> {
        if !self.permissions.can_read_history {
            self.log(
                now,
                "search_history",
                "refused: no history permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read browsing history".into());
        }
        let hits: Vec<HistoryEntry> = self
            .history
            .search(query)
            .into_iter()
            .take(MAX_RESULTS)
            .cloned()
            .collect();
        self.log(
            now,
            "search_history",
            format!("query {query:?}: {} entries returned", hits.len()),
            true,
            "read-only",
        );
        Ok(hits)
    }

    /// Most-visited sites; same history gate and audit as
    /// [`Self::search_history`].
    pub fn top_sites(&mut self, n: usize, now: i64) -> Result<Vec<HistoryEntry>, String> {
        if !self.permissions.can_read_history {
            self.log(
                now,
                "top_sites",
                "refused: no history permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read browsing history".into());
        }
        let hits: Vec<HistoryEntry> = self
            .history
            .top_sites(n.min(MAX_RESULTS))
            .into_iter()
            .cloned()
            .collect();
        self.log(
            now,
            "top_sites",
            format!("{} entries returned", hits.len()),
            true,
            "read-only",
        );
        Ok(hits)
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let p = self.permissions;
        let read_reason = if p.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let history_reason = if p.can_read_history {
            "allowed; every read is audited".to_string()
        } else {
            "permission denied: history needs its own grant".to_string()
        };
        let control_reason = if !p.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if p.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        let destructive_reason = if p.can_control {
            "allowed only with explicit confirmation (always required)".to_string()
        } else {
            "permission denied: agent has read-only access".to_string()
        };
        let info = |name, description, allowed, requires_confirmation, reason: String| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation,
            reason,
        };
        vec![
            info(
                "list_tabs",
                "List open tabs",
                p.can_read,
                false,
                read_reason.clone(),
            ),
            info(
                "list_bookmarks",
                "Search bookmarks",
                p.can_read,
                false,
                read_reason.clone(),
            ),
            info(
                "list_downloads",
                "List downloads and their state",
                p.can_read,
                false,
                read_reason.clone(),
            ),
            info(
                "privacy_settings",
                "Read privacy settings (never agent-writable)",
                p.can_read,
                false,
                read_reason,
            ),
            info(
                "search_history",
                "Search browsing history (audited)",
                p.can_read_history,
                false,
                history_reason.clone(),
            ),
            info(
                "top_sites",
                "Most-visited sites from history (audited)",
                p.can_read_history,
                false,
                history_reason,
            ),
            info(
                "open_tab",
                "Open a tab for an address or search (session record; GUI renders)",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "navigate_active",
                "Navigate the active tab to an address or search",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "close_tab",
                "Close a tab by index (restorable in the GUI)",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "add_bookmark",
                "Add or update a bookmark",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "remove_bookmark",
                "Remove a bookmark by id",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "cancel_download",
                "Cancel an unfinished download by id",
                p.can_control,
                p.require_confirmation,
                control_reason,
            ),
            info(
                "remove_history_entry",
                "Erase one URL from history",
                p.can_control,
                true,
                destructive_reason.clone(),
            ),
            info(
                "clear_data",
                "Clear history/downloads/cookies/cache/storage selection",
                p.can_control,
                true,
                destructive_reason.clone(),
            ),
            info(
                "start_download",
                "Download a URL to the Downloads folder (32 MiB cap, atomic save)",
                p.can_control,
                true,
                destructive_reason.clone(),
            ),
            info(
                "set_privacy_settings",
                "Change privacy settings",
                false,
                false,
                "never delegable: permission-changing settings are user-only".into(),
            ),
        ]
    }

    fn gate(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate_inner(
            action,
            confirmed,
            now,
            self.permissions.require_confirmation,
        )
    }

    /// Destructive erasure: confirmation is required even when
    /// the host turned it off for ordinary control actions.
    fn gate_destructive(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate_inner(action, confirmed, now, true)
    }

    fn gate_inner(
        &mut self,
        action: &str,
        confirmed: bool,
        now: i64,
        need_confirmation: bool,
    ) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        if need_confirmation && !confirmed {
            self.log(
                now,
                action,
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        Ok(())
    }

    /// Parse address-bar input the same way the GUI does,
    /// including the HTTPS-only upgrade. `Err` is the refusal
    /// reason (`javascript:`/`data:` and friends).
    fn resolve(&self, input: &str) -> Result<NavEntry, String> {
        match parse_address(input, self.privacy.search_engine) {
            Address::Internal(page) => Ok(NavEntry::new(page.url(), page.title())),
            Address::Web(mut url) => {
                if self
                    .privacy
                    .should_upgrade_to_https(&url.scheme, url.is_local())
                {
                    url.scheme = "https".into();
                }
                let title = url.host_label().to_string();
                Ok(NavEntry::new(url.display(), title))
            }
            Address::Search { query, url } => {
                Ok(NavEntry::new(url.display(), format!("{query} - Search")))
            }
            // Agents may not open data: URLs (arbitrary embedded
            // documents would also leak into audit details).
            Address::Data { .. } => Err("data: URLs are not agent-openable".into()),
            Address::Invalid { reason, .. } => Err(reason),
        }
    }

    pub fn open_tab(&mut self, input: &str, confirmed: bool, now: i64) -> Result<TabView, String> {
        self.gate("open_tab", confirmed, now)?;
        let entry = match self.resolve(input) {
            Ok(e) => e,
            Err(reason) => {
                self.log(
                    now,
                    "open_tab",
                    format!("refused address {input:?}: {reason}"),
                    false,
                    "no state changed",
                );
                return Err(reason);
            }
        };
        self.history
            .record(&entry.url, &entry.title, now.max(0) as u64);
        let index = self.session.open_tab(entry, true);
        let view = self.tab_view(index);
        self.log(
            now,
            "open_tab",
            format!("opened {} ({})", view.url, view.load_state),
            true,
            "close the tab to undo",
        );
        Ok(view)
    }

    pub fn navigate_active(
        &mut self,
        input: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<TabView, String> {
        self.gate("navigate_active", confirmed, now)?;
        let entry = match self.resolve(input) {
            Ok(e) => e,
            Err(reason) => {
                self.log(
                    now,
                    "navigate_active",
                    format!("refused address {input:?}: {reason}"),
                    false,
                    "no state changed",
                );
                return Err(reason);
            }
        };
        let before = self.session.active().current.url.clone();
        self.history
            .record(&entry.url, &entry.title, now.max(0) as u64);
        self.session.active_mut().navigate(entry);
        let view = self.tab_view(self.session.active_index());
        self.log(
            now,
            "navigate_active",
            format!("{before} -> {} ({})", view.url, view.load_state),
            true,
            "navigate back in the tab to undo",
        );
        Ok(view)
    }

    pub fn close_tab(&mut self, index: usize, confirmed: bool, now: i64) -> Result<String, String> {
        self.gate("close_tab", confirmed, now)?;
        match self.session.close_tab(index) {
            Some(title) => {
                self.log(
                    now,
                    "close_tab",
                    format!("closed tab {index} {title:?}"),
                    true,
                    "restore-closed in the GUI to undo",
                );
                Ok(title)
            }
            None => {
                self.log(
                    now,
                    "close_tab",
                    format!("no tab at index {index}"),
                    false,
                    "no state changed",
                );
                Err(format!("no tab at index {index}"))
            }
        }
    }

    pub fn add_bookmark(
        &mut self,
        title: &str,
        url: &str,
        folder: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<bool, String> {
        self.gate("add_bookmark", confirmed, now)?;
        // Only real web/internal addresses may be bookmarked;
        // refused schemes must not enter the library via an agent.
        if let Err(reason) = self.resolve(url) {
            self.log(
                now,
                "add_bookmark",
                format!("refused url {url:?}: {reason}"),
                false,
                "no state changed",
            );
            return Err(reason);
        }
        let created = self.bookmarks.add(title, url, folder, now.max(0) as u64);
        self.log(
            now,
            "add_bookmark",
            format!(
                "{} bookmark {url:?}",
                if created { "added" } else { "updated" }
            ),
            true,
            "remove the bookmark to undo",
        );
        Ok(created)
    }

    pub fn remove_bookmark(&mut self, id: u64, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("remove_bookmark", confirmed, now)?;
        let url = self
            .bookmarks
            .items()
            .iter()
            .find(|b| b.id == id)
            .map(|b| b.url.clone());
        if self.bookmarks.remove(id) {
            self.log(
                now,
                "remove_bookmark",
                format!("removed bookmark {id} {:?}", url.unwrap_or_default()),
                true,
                "re-add the bookmark to undo",
            );
            Ok(())
        } else {
            self.log(
                now,
                "remove_bookmark",
                format!("no bookmark {id}"),
                false,
                "no state changed",
            );
            Err(format!("no bookmark with id {id}"))
        }
    }

    pub fn cancel_download(&mut self, id: u64, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("cancel_download", confirmed, now)?;
        if self.downloads.cancel(id) {
            self.log(
                now,
                "cancel_download",
                format!("cancelled download {id}"),
                true,
                "a cancelled download cannot be resumed; start it again in the GUI",
            );
            Ok(())
        } else {
            self.log(
                now,
                "cancel_download",
                format!("download {id} missing or already finished"),
                false,
                "no state changed",
            );
            Err(format!("no unfinished download with id {id}"))
        }
    }

    pub fn remove_history_entry(
        &mut self,
        url: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate_destructive("remove_history_entry", confirmed, now)?;
        if self.history.remove(url) {
            self.log(
                now,
                "remove_history_entry",
                format!("erased history entry {url:?}"),
                true,
                "history erasure cannot be undone",
            );
            Ok(())
        } else {
            self.log(
                now,
                "remove_history_entry",
                format!("no history entry {url:?}"),
                false,
                "no state changed",
            );
            Err(format!("no history entry for {url}"))
        }
    }

    /// Download `url` through the engine and save it
    /// atomically (collision-safe name) into `dest_dir`, or
    /// the user's Downloads folder when None. Always requires
    /// explicit confirmation: it writes a file and uses the
    /// network. The recorded download is returned complete or
    /// failed with the honest reason; a refused scheme or
    /// missing confirmation is an error and audited.
    pub fn start_download(
        &mut self,
        url: &str,
        confirmed: bool,
        now: i64,
        dest_dir: Option<&std::path::Path>,
    ) -> Result<Download, String> {
        self.start_download_with(url, confirmed, now, dest_dir, crate::engine::fetch_download)
    }

    fn start_download_with(
        &mut self,
        url: &str,
        confirmed: bool,
        now: i64,
        dest_dir: Option<&std::path::Path>,
        fetch: impl FnOnce(&str) -> Result<crate::engine::Fetched, crate::engine::FetchError>,
    ) -> Result<Download, String> {
        self.gate_destructive("start_download", confirmed, now)?;
        // Public http/https only, checked before any fetch:
        // file:/data: would copy local files into Downloads,
        // loopback/private/link-local would reach internal
        // services. Confirmation does not override this.
        let mut url = match crate::engine::validate_download_url(url) {
            Ok(url) => url,
            Err(reason) => {
                self.log(
                    now,
                    "start_download",
                    format!("refused download URL {url:?}: {reason}"),
                    false,
                    "no state changed",
                );
                return Err(reason);
            }
        };
        // HTTPS-only applies to agent downloads too (public
        // hosts only reach this point, so no local exemption).
        if self.privacy.https_only && url.starts_with("http://") {
            url = format!("https://{}", &url["http://".len()..]);
        }
        let url = url.as_str();
        let fetched = match fetch(url) {
            Ok(fetched) => fetched,
            Err(e) => {
                let id = self.downloads.start(url, None, now.max(0) as u64);
                self.downloads.fail(id, format!("Download failed: {e}"));
                self.log(
                    now,
                    "start_download",
                    format!("failed {url}: {e}"),
                    false,
                    "failed entry can be cleared",
                );
                return Ok(self
                    .downloads
                    .items()
                    .iter()
                    .find(|d| d.id == id)
                    .cloned()
                    .unwrap());
            }
        };
        let disposition = crate::downloads::decide(
            &fetched.final_url,
            &fetched.content_type,
            &fetched.headers,
            None,
        );
        let filename = match disposition {
            crate::downloads::NavigationDisposition::Download { filename, .. } => filename,
            crate::downloads::NavigationDisposition::Render => {
                crate::library::filename_from_url(&fetched.final_url)
            }
        };
        let total = fetched.bytes.len() as u64;
        let id = self.downloads.start_named(
            &fetched.final_url,
            &filename,
            Some(total),
            now.max(0) as u64,
        );
        let fail = |api: &mut Self, message: String| -> Download {
            api.downloads.fail(id, message.clone());
            api.log(
                now,
                "start_download",
                format!("failed {}: {message}", fetched.final_url),
                false,
                "failed entry can be cleared",
            );
            api.downloads
                .items()
                .iter()
                .find(|d| d.id == id)
                .cloned()
                .unwrap()
        };
        if fetched.truncated {
            return Ok(fail(
                self,
                "Download failed: larger than the 32 MiB download limit; nothing was saved".into(),
            ));
        }
        if !(200..300).contains(&fetched.status) {
            return Ok(fail(
                self,
                format!(
                    "Download failed: server returned {} {}",
                    fetched.status, fetched.status_text
                ),
            ));
        }
        let dir = dest_dir
            .map(|d| d.to_path_buf())
            .unwrap_or_else(|| crate::downloads::downloads_dir(None));
        match crate::downloads::save_download(&dir, &filename, &fetched.bytes) {
            Ok(path) => {
                self.downloads.complete(id, total, &path.to_string_lossy());
                let warning = if crate::downloads::is_executable_name(&filename) {
                    " (executable file type - verify before opening)"
                } else {
                    ""
                };
                self.log(
                    now,
                    "start_download",
                    format!(
                        "downloaded {} to {}{warning}",
                        fetched.final_url,
                        path.display()
                    ),
                    true,
                    "delete the saved file to undo",
                );
                Ok(self
                    .downloads
                    .items()
                    .iter()
                    .find(|d| d.id == id)
                    .cloned()
                    .unwrap())
            }
            Err(e) => Ok(fail(self, format!("Download failed: could not save: {e}"))),
        }
    }

    pub fn clear_data(
        &mut self,
        selection: ClearSelection,
        confirmed: bool,
        now: i64,
    ) -> Result<ClearReport, String> {
        self.gate_destructive("clear_data", confirmed, now)?;
        // Counts come from the real engine jar/cache, and the
        // clear empties them, not just the counters.
        let (storage_origins, storage_entries) = crate::storage::storage_counts();
        self.stores = DataStores {
            cookie_count: crate::engine::cookie_count(),
            cache_bytes: crate::engine::cache_bytes(),
            storage_origins,
            storage_entries,
        };
        if selection.cookies {
            crate::engine::clear_cookies();
        }
        if selection.cache {
            crate::engine::clear_cache();
        }
        if selection.storage {
            crate::storage::clear_web_storage();
        }
        let report = apply_clear(
            selection,
            &mut self.history,
            &mut self.downloads,
            &mut self.stores,
        );
        self.log(
            now,
            "clear_data",
            format!(
                "cleared {} history, {} downloads, {} cookies, {} cache bytes, {} storage entries",
                report.history_removed,
                report.downloads_removed,
                report.cookies_removed,
                report.cache_bytes_removed,
                report.storage_entries_removed
            ),
            true,
            "clearing browsing data cannot be undone",
        );
        Ok(report)
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_api(perms: AgentPermissions) -> AgentApi {
        let mut history = History::new();
        history.record("https://example.com/", "Example", 1_700_000_000);
        history.record("https://rust-lang.org/", "Rust", 1_700_000_100);
        let mut bookmarks = Bookmarks::new();
        bookmarks.add("Example", "https://example.com/", "", 1_700_000_000);
        AgentApi::new(
            Session::new(),
            history,
            bookmarks,
            Downloads::new(),
            PrivacySettings::default(),
            perms,
        )
    }

    #[test]
    fn default_grant_cannot_read_history_or_control() {
        let mut api = demo_api(AgentPermissions::default());
        assert_eq!(api.list_tabs().unwrap().len(), 1);
        assert_eq!(api.list_bookmarks("").unwrap().len(), 1);
        let now = 1_700_000_200;
        assert!(api.search_history("example", now).is_err());
        assert!(api.top_sites(5, now).is_err());
        assert!(api.open_tab("example.com", true, now).is_err());
        assert!(api
            .clear_data(ClearSelection::default(), true, now)
            .is_err());
        assert_eq!(api.history.len(), 2);
        // Every refusal audited.
        assert_eq!(api.audit().len(), 4);
        assert!(api.audit().iter().all(|e| !e.ok));
    }

    #[test]
    fn history_reads_are_audited_and_capped() {
        let perms = AgentPermissions {
            can_read_history: true,
            ..AgentPermissions::default()
        };
        let mut api = demo_api(perms);
        let now = 1_700_000_200;
        let hits = api.search_history("example", now).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(api.top_sites(10, now).unwrap().len(), 2);
        assert_eq!(api.audit().len(), 2);
        assert!(api.audit().iter().all(|e| e.ok));
        // Audit detail carries counts, not returned URLs.
        assert!(!api.audit()[0].detail.contains("example.com"));
    }

    #[test]
    fn control_flow_confirmation_https_upgrade_and_refusals() {
        let perms = AgentPermissions {
            can_read: true,
            can_read_history: true,
            can_control: true,
            require_confirmation: true,
        };
        let mut api = demo_api(perms);
        let now = 1_700_000_200;
        assert!(api.open_tab("example.org", false, now).is_err());
        let tab = api.open_tab("http://example.org/page", true, now).unwrap();
        // HTTPS-only default upgrades; no engine, honestly labelled.
        assert_eq!(tab.url, "https://example.org/page");
        assert_eq!(tab.load_state, "no_engine");
        assert!(api.open_tab("javascript:alert(1)", true, now).is_err());
        assert!(api
            .add_bookmark("Bad", "data:text/html,hi", "", true, now)
            .is_err());
        assert!(api
            .add_bookmark("Org", "https://example.org/", "", true, now)
            .unwrap());
        let id = api.list_bookmarks("example.org").unwrap()[0].id;
        api.remove_bookmark(id, true, now).unwrap();
        assert!(api.remove_bookmark(999, true, now).is_err());
        let title = api.close_tab(tab.index, true, now).unwrap();
        assert!(!title.is_empty());
        assert!(api.audit().len() >= 8);
    }

    #[test]
    fn erasure_always_needs_confirmation() {
        // Host disabled confirmation for ordinary control; erasure
        // must still demand it.
        let perms = AgentPermissions {
            can_read: true,
            can_read_history: false,
            can_control: true,
            require_confirmation: false,
        };
        let mut api = demo_api(perms);
        let now = 1_700_000_200;
        assert!(api
            .remove_history_entry("https://example.com/", false, now)
            .is_err());
        assert!(api
            .clear_data(ClearSelection::default(), false, now)
            .is_err());
        assert_eq!(api.history.len(), 2);
        api.remove_history_entry("https://example.com/", true, now)
            .unwrap();
        let report = api
            .clear_data(ClearSelection::default(), true, now)
            .unwrap();
        assert_eq!(report.history_removed, 1);
        assert!(api.history.is_empty());
        // Ordinary control needed no confirmation.
        assert!(api.open_tab("example.net", false, now).is_ok());
    }

    #[test]
    fn actions_catalog_marks_unavailable_and_never_delegable() {
        let api = demo_api(AgentPermissions::default());
        let actions = api.actions();
        let find = |name: &str| actions.iter().find(|a| a.name == name).unwrap();
        assert!(!find("search_history").allowed);
        assert!(find("clear_data").requires_confirmation);
        assert!(!find("start_download").allowed);
        assert!(find("start_download").requires_confirmation);
        assert!(!find("set_privacy_settings").allowed);
    }

    #[test]
    fn start_download_requires_confirmation_and_saves_file() {
        let dir = std::env::temp_dir().join(format!(
            "crabby-browser-agent-download-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut api = demo_api(AgentPermissions {
            can_read: true,
            can_read_history: false,
            can_control: true,
            require_confirmation: false,
        });
        let now = 1_700_000_200;
        // Confirmation always required, even with it disabled
        // for ordinary control.
        assert!(api
            .start_download("https://example.com/report.txt", false, now, Some(&dir))
            .is_err());
        // Local/private targets are refused even confirmed:
        // an agent download must never copy a local file or
        // reach an internal service into Downloads.
        for url in [
            "javascript:alert(1)",
            "file:///home/user/.ssh/id_rsa",
            "FILE:///etc/passwd",
            "data:text/plain,hello",
            "http://127.0.0.1:8080/admin",
            "http://2130706433/admin",
            "http://169.254.169.254/latest/meta-data/",
            "https://192.168.1.1/router",
            "https://localhost/secret",
        ] {
            assert!(
                api.start_download(url, true, now, Some(&dir)).is_err(),
                "{url}"
            );
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        // Success path via injected fetch (public hosts only
        // reach the fetcher; https-only upgrades http first).
        let done = api
            .start_download_with(
                "http://example.com/report.txt",
                true,
                now,
                Some(&dir),
                |url| {
                    assert_eq!(url, "https://example.com/report.txt");
                    Ok(crate::engine::Fetched {
                        final_url: url.to_string(),
                        status: 200,
                        content_type: "text/plain".into(),
                        body: "hello download".into(),
                        bytes: b"hello download".to_vec(),
                        is_html: false,
                        headers: vec![("content-type".into(), "text/plain".into())],
                        status_text: "OK".into(),
                        truncated: false,
                        body_truncated: false,
                        from_cache: false,
                    })
                },
            )
            .unwrap();
        assert_eq!(done.state, crate::library::DownloadState::Complete);
        let saved = done.saved_path.expect("saved path");
        assert_eq!(std::fs::read(&saved).unwrap(), b"hello download");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
