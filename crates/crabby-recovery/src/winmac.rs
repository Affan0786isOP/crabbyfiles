//! Windows System Restore / VSS + macOS Time Machine backends.
//!
//! Read-only enumeration only, matching this crate's safety posture:
//! nothing here creates, deletes or applies a restore point.
//!
//! - Windows: `vssadmin list shadows` (shadow copies, needs
//!   elevation) + `reagentc /info` (WinRE status).
//! - macOS: `tmutil destinationinfo`, `tmutil listbackups`
//!   (may need Full Disk Access), `tmutil status`.
//!
//! Parsers are pure and fixture-tested on Linux; execution is
//! cross-checked for `x86_64-pc-windows-gnu` / `aarch64-apple-darwin`
//! but **not yet run on real Windows/macOS hardware**. Permission
//! failures become `PermissionDenied` providers with the tool's own
//! words — never invented restore points.

use crate::{
    format_unix_utc, now_unix, sane_point_time, unix_from_ymd_hms, RestorePoint, SnapshotKind,
};
#[cfg(any(windows, target_os = "macos"))]
use crate::{Provider, ProviderKind, ProviderStatus};

// ---------- Windows parsers ----------

/// Parse a vssadmin creation time like "12/15/2026 10:00:00 AM"
/// (also accepts 24h and ISO-ish forms). Treated as UTC for sorting;
/// the label keeps the reported string.
pub fn parse_vss_creation_time(s: &str) -> Option<i64> {
    let s = s.trim();
    // ISO: 2026-12-15 10:00:00 (exact shape, exact length)
    if s.len() == 19 && s.as_bytes().get(4) == Some(&b'-') {
        if s.as_bytes().get(7) != Some(&b'-')
            || !matches!(s.as_bytes().get(10), Some(b' ') | Some(b'T'))
            || s.as_bytes().get(13) != Some(&b':')
            || s.as_bytes().get(16) != Some(&b':')
        {
            return None;
        }
        let num = |a: usize, b: usize| -> Option<i64> {
            let f = s.get(a..b)?;
            if f.bytes().all(|c| c.is_ascii_digit()) {
                f.parse().ok()
            } else {
                None
            }
        };
        return unix_from_ymd_hms(
            num(0, 4)?,
            num(5, 7)? as u32,
            num(8, 10)? as u32,
            num(11, 13)? as u32,
            num(14, 16)? as u32,
            num(17, 19)? as u32,
        );
    }
    // M/D/YYYY h:mm:ss AM|PM (extra tokens refuse)
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    let (date, time) = (parts[0], parts[1]);
    let ampm = parts.get(2).copied().unwrap_or("");
    if !ampm.is_empty() && !ampm.eq_ignore_ascii_case("AM") && !ampm.eq_ignore_ascii_case("PM") {
        return None;
    }
    let dparts: Vec<&str> = date.split('/').collect();
    let tparts: Vec<&str> = time.split(':').collect();
    if dparts.len() != 3 || tparts.len() != 3 || dparts[2].len() != 4 {
        return None;
    }
    let num = |f: &str| -> Option<i64> {
        if !f.is_empty() && f.len() <= 4 && f.bytes().all(|c| c.is_ascii_digit()) {
            f.parse().ok()
        } else {
            None
        }
    };
    let mo = num(dparts[0])? as u32;
    let d = num(dparts[1])? as u32;
    let y = num(dparts[2])?;
    let mut h = num(tparts[0])? as u32;
    let mi = num(tparts[1])? as u32;
    let sec = num(tparts[2])? as u32;
    if ampm.is_empty() {
        if h > 23 {
            return None;
        }
    } else {
        if !(1..=12).contains(&h) {
            return None;
        }
        if ampm.eq_ignore_ascii_case("PM") && h < 12 {
            h += 12;
        } else if ampm.eq_ignore_ascii_case("AM") && h == 12 {
            h = 0;
        }
    }
    unix_from_ymd_hms(y, mo, d, h, mi, sec)
}

fn is_guid(s: &str) -> bool {
    let groups: Vec<&str> = s.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(len, g)| g.len() == *len && g.bytes().all(|c| c.is_ascii_hexdigit()))
}

/// Parse `vssadmin list shadows`:
/// ```text
/// Contents of shadow copy set ID: {11111111-...}
///    Contained 1 shadow copies at creation time: 12/15/2026 10:00:00 AM
///       Shadow Copy ID: {22222222-...}
///       Original Volume: (C:)\\?\Volume{...}\
///       Shadow Copy Volume: \\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy1
///       Originating Machine: DESKTOP-1
///       Service Machine: DESKTOP-1
///       Provider: 'Microsoft Software Shadow Copy provider 1.0'
///       Type: ClientAccessible
///       Attributes: Persistent, Client-accessible, No auto release, Differential
/// ```
/// Note: System Restore points are ClientAccessible shadow copies;
/// vssadmin does not expose the restore-point description, so the
/// label is the creation time + volume, not an invented name.
pub fn parse_vssadmin_shadows(text: &str) -> Vec<RestorePoint> {
    let mut points = Vec::new();
    let mut creation: Option<String> = None;
    let mut shadow_id: Option<String> = None;
    let mut original_volume: Option<String> = None;
    let mut kind = SnapshotKind::System;
    let flush = |points: &mut Vec<RestorePoint>,
                 creation: &Option<String>,
                 shadow_id: &Option<String>,
                 original_volume: &Option<String>,
                 kind: SnapshotKind| {
        // Garbage lines are not points: only a GUID-shaped
        // Shadow Copy ID counts, and verified additionally
        // needs a parseable, sane creation time.
        if let Some(id) = shadow_id.as_ref().filter(|id| is_guid(id)) {
            let created_label = creation.clone().unwrap_or_else(|| "unknown time".into());
            let created_unix = creation.as_deref().and_then(parse_vss_creation_time);
            let verified = created_unix
                .map(|t| sane_point_time(t, now_unix()))
                .unwrap_or(false);
            points.push(RestorePoint {
                id: format!("windows-restore:{id}"),
                provider_id: "windows-restore".into(),
                label: match original_volume {
                    Some(v) => format!("Shadow copy of {v} — {created_label}"),
                    None => format!("Shadow copy — {created_label}"),
                },
                created_unix,
                created_label,
                kind,
                size_bytes: None,
                description: "Read from vssadmin list shadows. Restore-point descriptions are not exposed by vssadmin; WinRE/System Restore is authoritative for applying.".into(),
                verified,
                tags: vec!["vss".into()],
            });
        }
    };
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.split("creation time:").nth(1) {
            // A new set's creation time arrives before its Shadow
            // Copy ID; flush the previous copy with ITS time first.
            if shadow_id.is_some() {
                flush(&mut points, &creation, &shadow_id, &original_volume, kind);
                shadow_id = None;
                original_volume = None;
            }
            creation = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("Shadow Copy ID:") {
            // A new shadow copy in the same set: flush the previous.
            flush(&mut points, &creation, &shadow_id, &original_volume, kind);
            shadow_id = Some(rest.trim().trim_matches(['{', '}']).to_string());
            original_volume = None;
            kind = SnapshotKind::System;
        } else if let Some(rest) = line.strip_prefix("Original Volume:") {
            // "(C:)\\?\Volume{...}\" -> "C:"
            let rest = rest.trim();
            original_volume = Some(
                rest.trim_start_matches('(')
                    .split(')')
                    .next()
                    .unwrap_or(rest)
                    .to_string(),
            );
        } else if let Some(rest) = line.strip_prefix("Type:") {
            kind = if rest.trim().eq_ignore_ascii_case("ClientAccessible") {
                SnapshotKind::System
            } else {
                SnapshotKind::Unknown
            };
        }
    }
    flush(&mut points, &creation, &shadow_id, &original_volume, kind);
    points
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReagentcInfo {
    pub winre_enabled: Option<bool>,
    pub winre_location: Option<String>,
}

/// Parse `reagentc /info`:
/// ```text
/// Windows Recovery Environment (Windows RE) and system reset configuration
///     Windows RE status:         Enabled
///     Windows RE location:       \\?\GLOBALROOT\device\harddisk0\partition4\Recovery\WindowsRE
/// ```
pub fn parse_reagentc_info(text: &str) -> ReagentcInfo {
    let mut info = ReagentcInfo::default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Windows RE status:") {
            let v = rest.trim().to_ascii_lowercase();
            info.winre_enabled = if v.starts_with("enabled") {
                Some(true)
            } else if v.starts_with("disabled") {
                Some(false)
            } else {
                None
            };
        } else if let Some(rest) = line.strip_prefix("Windows RE location:") {
            let v = rest.trim();
            if !v.is_empty() {
                info.winre_location = Some(v.to_string());
            }
        }
    }
    info
}

// ---------- macOS tmutil parsers ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TmDestination {
    pub name: Option<String>,
    pub mount_point: Option<String>,
    pub id: Option<String>,
    pub configured: bool,
}

/// Parse `tmutil destinationinfo`:
/// ```text
/// ====================================================
/// Name          : Backup
/// Kind          : Local
/// Mount Point   : /Volumes/Backup
/// ID            : 12345678-1234-1234-1234-1234567890AB
/// ```
/// or "No destinations configured".
pub fn parse_tmutil_destinationinfo(text: &str) -> TmDestination {
    let mut dest = TmDestination::default();
    if text
        .to_ascii_lowercase()
        .contains("no destinations configured")
    {
        return dest;
    }
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "Name" if dest.name.is_none() => dest.name = Some(value.to_string()),
            "Mount Point" if dest.mount_point.is_none() => {
                dest.mount_point = Some(value.to_string())
            }
            "ID" if dest.id.is_none() => dest.id = Some(value.to_string()),
            _ => {}
        }
    }
    dest.configured = dest.name.is_some() || dest.mount_point.is_some();
    dest
}

/// Parse `tmutil listbackups` paths, e.g.
/// `/Volumes/Backup/Backups.backupdb/MyMac/2026-12-15-101500` or
/// newer APFS form `.../2026-12-15-101500.backup`.
pub fn parse_tmutil_listbackups(text: &str) -> Vec<RestorePoint> {
    let mut points = Vec::new();
    for line in text.lines() {
        let path = line.trim();
        if path.is_empty() {
            continue;
        }
        // Garbage lines are not backups: only absolute paths
        // whose leaf is a real timestamp count.
        if !path.starts_with('/') {
            continue;
        }
        let leaf = path.rsplit('/').next().unwrap_or(path);
        let stamp = leaf.strip_suffix(".backup").unwrap_or(leaf);
        // YYYY-MM-DD-HHMMSS
        let created_unix = (|| {
            let mut parts = stamp.split('-');
            let y: i64 = parts.next()?.parse().ok()?;
            let mo: u32 = parts.next()?.parse().ok()?;
            let d: u32 = parts.next()?.parse().ok()?;
            let hms = parts.next()?;
            if hms.len() != 6 {
                return None;
            }
            let h: u32 = hms[0..2].parse().ok()?;
            let mi: u32 = hms[2..4].parse().ok()?;
            let sec: u32 = hms[4..6].parse().ok()?;
            if parts.next().is_some() {
                return None;
            }
            unix_from_ymd_hms(y, mo, d, h, mi, sec)
        })();
        let Some(created) = created_unix else {
            continue;
        };
        let verified = sane_point_time(created, now_unix());
        points.push(RestorePoint {
            id: format!("time-machine:{path}"),
            provider_id: "time-machine".into(),
            label: format!("Time Machine backup {}", format_unix_utc(created)),
            created_unix,
            created_label: stamp.to_string(),
            kind: SnapshotKind::Scheduled,
            size_bytes: None,
            description: "Read from tmutil listbackups. Restore via macOS Recovery / Migration Assistant; the backup disk is authoritative.".into(),
            verified,
            tags: vec!["time-machine".into()],
        });
    }
    points
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TmStatus {
    pub running: Option<bool>,
    pub percent: Option<f64>,
}

/// Parse `tmutil status` (old-style plist dict):
/// ```text
/// Backup session status:
/// {
///     ClientID = "com.apple.backupd";
///     Percent = "0.42";
///     Running = 1;
/// }
/// ```
pub fn parse_tmutil_status(text: &str) -> TmStatus {
    let mut status = TmStatus::default();
    for line in text.lines() {
        let line = line.trim().trim_end_matches(';');
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim().trim_matches('"');
            match key.trim() {
                "Running" => {
                    status.running = match value {
                        "1" => Some(true),
                        "0" => Some(false),
                        _ => None,
                    }
                }
                // NaN/inf are not percents; finite values clamp
                // into 0..=1 instead of rendering 4200%.
                "Percent" => {
                    status.percent = value
                        .parse::<f64>()
                        .ok()
                        .filter(|p| p.is_finite())
                        .map(|p| p.clamp(0.0, 1.0))
                }
                _ => {}
            }
        }
    }
    status
}

// ---------- execution ----------

#[cfg(any(windows, target_os = "macos"))]
fn run_capture(prog: &str, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("could not run {prog}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if stderr.is_empty() {
            stdout.trim().to_string()
        } else {
            stderr
        };
        Err(format!(
            "{prog} {}: {}",
            args.join(" "),
            msg.lines().next().unwrap_or("").trim()
        ))
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn looks_like_permission_denied(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("permission")
        || lower.contains("access denied")
        || lower.contains("administrator")
        || lower.contains("not authorized")
        || lower.contains("full disk access")
        || lower.contains("operation not permitted")
}

#[cfg(windows)]
pub(crate) fn detect_windows_restore(points: &mut Vec<RestorePoint>) -> Provider {
    let winre = run_capture("reagentc", &["/info"])
        .map(|t| parse_reagentc_info(&t))
        .unwrap_or_default();
    let winre_note = match winre.winre_enabled {
        Some(true) => " WinRE is enabled (reagentc /info).",
        Some(false) => " WinRE is DISABLED (reagentc /info) — recovery boot may not work.",
        None => "",
    };
    match run_capture("vssadmin", &["list", "shadows"]) {
        Ok(text) => {
            let mut found = parse_vssadmin_shadows(&text);
            let count = found.len();
            points.append(&mut found);
            Provider {
                kind: ProviderKind::WindowsRestore,
                status: ProviderStatus::Available,
                detail: format!(
                    "Enumerated {count} shadow cop{} via vssadmin list shadows (unverified on hardware).{winre_note}",
                    if count == 1 { "y" } else { "ies" }
                ),
                executable: Some("vssadmin".into()),
                store_path: winre.winre_location,
            }
        }
        Err(e) => Provider {
            kind: ProviderKind::WindowsRestore,
            status: if looks_like_permission_denied(&e) {
                ProviderStatus::PermissionDenied
            } else {
                ProviderStatus::NotConfigured
            },
            detail: format!(
                "Shadow copies could not be enumerated ({e}). vssadmin needs administrator rights; no points are claimed.{winre_note}"
            ),
            executable: Some("vssadmin".into()),
            store_path: winre.winre_location,
        },
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn detect_time_machine(points: &mut Vec<RestorePoint>) -> Provider {
    let dest = run_capture("tmutil", &["destinationinfo"])
        .map(|t| parse_tmutil_destinationinfo(&t))
        .unwrap_or_default();
    if !dest.configured {
        return Provider {
            kind: ProviderKind::TimeMachine,
            status: ProviderStatus::NotConfigured,
            detail: "No Time Machine destination is configured (tmutil destinationinfo). No backups are claimed.".into(),
            executable: Some("tmutil".into()),
            store_path: None,
        };
    }
    let status = run_capture("tmutil", &["status"])
        .map(|t| parse_tmutil_status(&t))
        .unwrap_or_default();
    let running_note = match (status.running, status.percent) {
        (Some(true), Some(p)) => format!(" A backup is running ({:.0}%).", p * 100.0),
        (Some(true), None) => " A backup is currently running.".into(),
        _ => String::new(),
    };
    match run_capture("tmutil", &["listbackups"]) {
        Ok(text) => {
            let mut found = parse_tmutil_listbackups(&text);
            let count = found.len();
            points.append(&mut found);
            Provider {
                kind: ProviderKind::TimeMachine,
                status: ProviderStatus::Available,
                detail: format!(
                    "Destination {} via tmutil; {count} backup(s) listed (unverified on hardware).{running_note}",
                    dest.name.as_deref().unwrap_or("(unnamed)")
                ),
                executable: Some("tmutil".into()),
                store_path: dest.mount_point,
            }
        }
        Err(e) => Provider {
            kind: ProviderKind::TimeMachine,
            status: if looks_like_permission_denied(&e) {
                ProviderStatus::PermissionDenied
            } else {
                ProviderStatus::Available
            },
            detail: format!(
                "Time Machine destination {} is configured but backups could not be listed ({e}). Listing usually needs Full Disk Access; no backups are claimed.{running_note}",
                dest.name.as_deref().unwrap_or("(unnamed)")
            ),
            executable: Some("tmutil".into()),
            store_path: dest.mount_point,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vssadmin_fixture() {
        let text = "\
vssadmin 1.1 - Volume Shadow Copy Service administrative command-line tool
(C) Copyright 2001-2013 Microsoft Corp.

Contents of shadow copy set ID: {11111111-2222-3333-4444-555555555555}
   Contained 1 shadow copies at creation time: 12/15/2026 10:00:00 AM
      Shadow Copy ID: {AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}
      Original Volume: (C:)\\\\?\\Volume{99999999-8888-7777-6666-555555555555}\\
      Shadow Copy Volume: \\\\?\\GLOBALROOT\\Device\\HarddiskVolumeShadowCopy1
      Originating Machine: DESKTOP-1
      Service Machine: DESKTOP-1
      Provider: 'Microsoft Software Shadow Copy provider 1.0'
      Type: ClientAccessible
      Attributes: Persistent, Client-accessible, No auto release, Differential

Contents of shadow copy set ID: {22222222-3333-4444-5555-666666666666}
   Contained 1 shadow copies at creation time: 12/10/2026 11:30:00 PM
      Shadow Copy ID: {BBBBBBBB-CCCC-DDDD-EEEE-FFFFFFFFFFFF}
      Original Volume: (C:)\\\\?\\Volume{99999999-8888-7777-6666-555555555555}\\
      Type: ClientAccessible
";
        let points = parse_vssadmin_shadows(text);
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].provider_id, "windows-restore");
        assert!(points[0].label.contains("C:"), "{}", points[0].label);
        assert!(points[0].created_unix.is_some());
        // PM handling: second point is 5 days earlier, 23:30.
        assert!(points[0].created_unix > points[1].created_unix);
        assert_eq!(
            parse_vss_creation_time("12/15/2026 12:00:00 AM"),
            unix_from_ymd_hms(2026, 12, 15, 0, 0, 0)
        );
        assert_eq!(
            parse_vss_creation_time("12/15/2026 12:00:00 PM"),
            unix_from_ymd_hms(2026, 12, 15, 12, 0, 0)
        );
        assert!(parse_vssadmin_shadows("No items found that satisfy the query.").is_empty());
        // Garbage shadow IDs / dates are not verified points.
        let garbage = "Shadow Copy ID: not-a-guid\nType: ClientAccessible\n";
        assert!(parse_vssadmin_shadows(garbage).is_empty());
        let undated = "Shadow Copy ID: {AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}\n";
        let pts = parse_vssadmin_shadows(undated);
        assert_eq!(pts.len(), 1);
        assert!(!pts[0].verified);
        assert_eq!(parse_vss_creation_time("2/30/2026 10:00:00 AM"), None);
        assert_eq!(parse_vss_creation_time("12/15/2026 13:00:00 PM"), None);
        assert_eq!(parse_vss_creation_time("12/15/2026 10:00:00 XM"), None);
        assert_eq!(parse_vss_creation_time("2026-02-30 10:00:00"), None);
    }

    #[test]
    fn reagentc_fixture() {
        let text = "\
Windows Recovery Environment (Windows RE) and system reset configuration
Information:

    Windows RE status:         Enabled
    Windows RE location:       \\\\?\\GLOBALROOT\\device\\harddisk0\\partition4\\Recovery\\WindowsRE
    Boot Configuration Data (BCD) identifier:  {12345678-1234-1234-1234-1234567890ab}
";
        let info = parse_reagentc_info(text);
        assert_eq!(info.winre_enabled, Some(true));
        assert!(info.winre_location.unwrap().contains("WindowsRE"));
        assert_eq!(
            parse_reagentc_info("    Windows RE status:         Disabled\n").winre_enabled,
            Some(false)
        );
    }

    #[test]
    fn tmutil_fixtures() {
        let dest = parse_tmutil_destinationinfo(
            "====================================================\nName          : Backup\nKind          : Local\nMount Point   : /Volumes/Backup\nID            : 12345678-1234-1234-1234-1234567890AB\n",
        );
        assert!(dest.configured);
        assert_eq!(dest.name.as_deref(), Some("Backup"));
        assert_eq!(dest.mount_point.as_deref(), Some("/Volumes/Backup"));
        assert!(!parse_tmutil_destinationinfo("No destinations configured.").configured);

        let points = parse_tmutil_listbackups(
            "/Volumes/Backup/Backups.backupdb/MyMac/2026-12-14-101500\n/Volumes/Backup/Backups.backupdb/MyMac/2026-12-15-101500.backup\n",
        );
        assert_eq!(points.len(), 2);
        assert!(points[1].created_unix > points[0].created_unix);
        assert_eq!(points[0].provider_id, "time-machine");

        let status = parse_tmutil_status(
            "Backup session status:\n{\n    Percent = \"0.42\";\n    Running = 1;\n}\n",
        );
        assert_eq!(status.running, Some(true));
        assert_eq!(status.percent, Some(0.42));
        assert_eq!(
            parse_tmutil_status("{\n    Running = 0;\n}").running,
            Some(false)
        );
        // Garbage backup lines skipped; percent clamped/sane.
        assert!(parse_tmutil_listbackups("garbage\nnot a path\n/Volumes/B/nope\n").is_empty());
        assert_eq!(parse_tmutil_status("Percent = \"NaN\";").percent, None);
        assert_eq!(parse_tmutil_status("Percent = \"inf\";").percent, None);
        assert_eq!(parse_tmutil_status("Percent = \"42\";").percent, Some(1.0));
        assert_eq!(parse_tmutil_status("Percent = \"-1\";").percent, Some(0.0));
        assert!(!parse_tmutil_destinationinfo("Name          :\nMount Point   :\n").configured);
    }
}
