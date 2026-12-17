//! Persisted Store state: installed versions, per-app version
//! history (rollback targets), update channel, and the
//! anti-rollback clock (newest manifest epoch ever accepted).
//!
//! Honesty rules:
//! - Only real, signature-verified installs are recorded here.
//!   The GUI's preview/simulated lifecycle never writes this file,
//!   so a simulated "installed" chip can never become a persisted
//!   claim after restart.
//! - Parsing is strict and fails closed: a malformed state file is
//!   an error the caller surfaces, never a silent reset to empty
//!   (which would also reset the anti-rollback clock).
//! - Saves are atomic (sibling temp + rename).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::channels::{Channel, VersionHistory};
use crate::Version;

pub const STATE_FILE: &str = "store-state.txt";
const HEADER: &str = "crabby-store-state v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreState {
    pub channel: Channel,
    /// Newest `generated-at` epoch of any manifest this device has
    /// accepted. A fetched manifest older than this is a rollback
    /// replay and is refused even if its signature verifies.
    pub last_seen_manifest_epoch: Option<i64>,
    pub installed: BTreeMap<String, Version>,
    pub history: BTreeMap<String, VersionHistory>,
}

impl Default for StoreState {
    fn default() -> Self {
        Self {
            channel: Channel::Stable,
            last_seen_manifest_epoch: None,
            installed: BTreeMap::new(),
            history: BTreeMap::new(),
        }
    }
}

impl StoreState {
    pub fn encode(&self) -> String {
        let mut s = format!("{HEADER}\nchannel: {}\n", self.channel.name());
        if let Some(epoch) = self.last_seen_manifest_epoch {
            s.push_str(&format!("last-seen-manifest-epoch: {epoch}\n"));
        }
        for (id, version) in &self.installed {
            s.push_str(&format!("installed: {id}|{}\n", version.raw));
        }
        for (id, history) in &self.history {
            for line in history.encode().lines() {
                s.push_str(&format!("history: {id}|{line}\n"));
            }
        }
        s
    }

    pub fn decode(text: &str) -> Result<StoreState, String> {
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return Err("store state: bad header".into());
        }
        let mut state = StoreState::default();
        let mut seen_channel = false;
        for (i, line) in lines.enumerate() {
            let bad = |what: &str| format!("store state line {}: {what}", i + 2);
            if line.is_empty() {
                continue;
            }
            if let Some(v) = line.strip_prefix("channel: ") {
                if seen_channel {
                    return Err(bad("duplicate channel"));
                }
                seen_channel = true;
                state.channel = Channel::parse(v);
                if state.channel.name() != v {
                    return Err(bad("channel name is not canonical"));
                }
            } else if let Some(v) = line.strip_prefix("last-seen-manifest-epoch: ") {
                if state.last_seen_manifest_epoch.is_some() {
                    return Err(bad("duplicate last-seen-manifest-epoch"));
                }
                state.last_seen_manifest_epoch = Some(v.parse().map_err(|_| bad("bad epoch"))?);
            } else if let Some(v) = line.strip_prefix("installed: ") {
                let (id, version) = v
                    .split_once('|')
                    .ok_or_else(|| bad("installed needs id|version"))?;
                if id.is_empty() || id.contains(char::is_whitespace) {
                    return Err(bad("bad app id"));
                }
                let version = Version::parse(version).ok_or_else(|| bad("bad version"))?;
                if state.installed.insert(id.to_string(), version).is_some() {
                    return Err(bad("duplicate installed app"));
                }
            } else if let Some(v) = line.strip_prefix("history: ") {
                let (id, rest) = v
                    .split_once('|')
                    .ok_or_else(|| bad("history needs id|version|epoch|known-good"))?;
                if id.is_empty() || id.contains(char::is_whitespace) {
                    return Err(bad("bad app id"));
                }
                let parsed = VersionHistory::decode(&format!("{rest}\n")).map_err(|e| bad(&e))?;
                state
                    .history
                    .entry(id.to_string())
                    .or_default()
                    .entries
                    .extend(parsed.entries);
            } else {
                return Err(bad("unknown record"));
            }
        }
        if !seen_channel {
            return Err("store state: missing channel".into());
        }
        Ok(state)
    }

    /// Record a verified install. The version being replaced is
    /// marked known-good in history (it was running until now),
    /// which is what makes it a legitimate rollback target; the
    /// new version starts unproven.
    pub fn record_install(&mut self, app_id: &str, version: Version, now_unix: i64) {
        if let Some(previous) = self.installed.get(app_id).cloned() {
            if previous != version {
                let history = self.history.entry(app_id.to_string()).or_default();
                if !history.entries.iter().any(|r| r.version == previous) {
                    history.record(previous, now_unix, true);
                } else {
                    for record in &mut history.entries {
                        if record.version == previous {
                            record.known_good = true;
                        }
                    }
                }
            }
        }
        self.history.entry(app_id.to_string()).or_default().record(
            version.clone(),
            now_unix,
            false,
        );
        self.installed.insert(app_id.to_string(), version);
    }

    /// Record a completed, verified rollback to `version`.
    /// Unlike [`Self::record_install`], the version being left is
    /// *not* marked known-good (the user is leaving it precisely
    /// because it misbehaved), and the target is recorded
    /// known-good (it was the known-good history entry the
    /// rollback planner selected).
    pub fn record_rollback(&mut self, app_id: &str, version: Version, now_unix: i64) {
        if let Some(previous) = self.installed.get(app_id).cloned() {
            if previous != version {
                if let Some(history) = self.history.get_mut(app_id) {
                    for record in &mut history.entries {
                        if record.version == previous {
                            record.known_good = false;
                        }
                    }
                }
            }
        }
        self.history
            .entry(app_id.to_string())
            .or_default()
            .record(version.clone(), now_unix, true);
        self.installed.insert(app_id.to_string(), version);
    }

    pub fn record_uninstall(&mut self, app_id: &str) -> Option<Version> {
        self.installed.remove(app_id)
    }

    /// Advance the anti-rollback clock; never moves backwards.
    pub fn note_accepted_manifest(&mut self, generated_at_epoch: i64) {
        self.last_seen_manifest_epoch = Some(
            self.last_seen_manifest_epoch
                .map(|last| last.max(generated_at_epoch))
                .unwrap_or(generated_at_epoch),
        );
    }

    /// Natural rollback target for an installed app, if history
    /// has a known-good older version.
    pub fn rollback_target(&self, app_id: &str) -> Option<Version> {
        let current = self.installed.get(app_id)?;
        self.history
            .get(app_id)?
            .last_known_good_before(current)
            .map(|r| r.version.clone())
    }
}

pub fn state_path(home: &Path) -> PathBuf {
    home.join(STATE_FILE)
}

/// `Ok(None)` = no state file yet (first run / preview mode).
/// A present-but-malformed file is an error, never a reset.
pub fn load_state(home: &Path) -> Result<Option<StoreState>, String> {
    let path = state_path(home);
    if !path.is_file() {
        return Ok(None);
    }
    let text =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    StoreState::decode(&text).map(Some)
}

pub fn save_state(home: &Path, state: &StoreState) -> Result<PathBuf, String> {
    fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let path = state_path(home);
    let tmp = home.join(format!(".store-state.tmp-{}", std::process::id()));
    {
        let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(state.encode().as_bytes())
            .map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    match fs::rename(&tmp, &path) {
        Ok(()) => Ok(path),
        Err(e) => {
            if path.exists() {
                let _ = fs::remove_file(&path);
                fs::rename(&tmp, &path)
                    .map(|_| path)
                    .map_err(|_| e.to_string())
            } else {
                let _ = fs::remove_file(&tmp);
                Err(e.to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn state_round_trip_and_strictness() {
        let mut state = StoreState {
            channel: Channel::Beta,
            ..Default::default()
        };
        state.record_install("com.crabbyfiles.files", v("0.1.3"), 100);
        state.record_install("com.crabbyfiles.files", v("0.1.4"), 200);
        state.note_accepted_manifest(1_700_000_000);
        state.note_accepted_manifest(1_600_000_000); // never backwards
        assert_eq!(state.last_seen_manifest_epoch, Some(1_700_000_000));
        // Previous version became the known-good rollback target.
        assert_eq!(
            state.rollback_target("com.crabbyfiles.files"),
            Some(v("0.1.3"))
        );
        let decoded = StoreState::decode(&state.encode()).unwrap();
        assert_eq!(decoded, state);
        // Strict: unknown record, duplicate installed, bad header.
        assert!(StoreState::decode("nope\nchannel: stable\n").is_err());
        assert!(StoreState::decode("crabby-store-state v1\nchannel: stable\nbogus: 1\n").is_err());
        assert!(StoreState::decode(
            "crabby-store-state v1\nchannel: stable\ninstalled: a|1.0.0\ninstalled: a|2.0.0\n"
        )
        .is_err());
        assert!(StoreState::decode("crabby-store-state v1\ninstalled: a|1.0.0\n").is_err());
    }

    #[test]
    fn record_rollback_history_marks_target_good_and_leaver_not() {
        let mut state = StoreState::default();
        state.record_install("com.crabbyfiles.files", v("0.1.3"), 100);
        state.record_install("com.crabbyfiles.files", v("0.1.4"), 200);
        assert_eq!(
            state.rollback_target("com.crabbyfiles.files"),
            Some(v("0.1.3"))
        );
        state.record_rollback("com.crabbyfiles.files", v("0.1.3"), 300);
        assert_eq!(
            state.installed.get("com.crabbyfiles.files"),
            Some(&v("0.1.3"))
        );
        let history = &state.history["com.crabbyfiles.files"];
        // The version rolled back to is known-good; the version
        // left behind is not, so it never becomes a future
        // rollback target by accident.
        assert!(history
            .entries
            .iter()
            .filter(|r| r.version == v("0.1.3"))
            .all(|r| r.known_good));
        assert!(history
            .entries
            .iter()
            .filter(|r| r.version == v("0.1.4"))
            .all(|r| !r.known_good));
        assert_eq!(state.rollback_target("com.crabbyfiles.files"), None);
        // Round-trips through the strict text format.
        assert_eq!(StoreState::decode(&state.encode()).unwrap(), state);
    }

    #[test]
    fn save_load_and_malformed_file_is_error_not_reset() {
        let dir = std::env::temp_dir().join(format!("crabby-store-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(load_state(&dir).unwrap(), None);
        let mut state = StoreState::default();
        state.record_install("com.crabbyfiles.store", v("0.1.0"), 1);
        save_state(&dir, &state).unwrap();
        assert_eq!(load_state(&dir).unwrap(), Some(state));
        fs::write(state_path(&dir), "garbage").unwrap();
        assert!(load_state(&dir).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
