//! Settings complete-OS depth: Defragment and Optimize Drives
//! model.
//!
//! The classic `dfrgui.exe` surface as a pure model: which
//! action (if any) is appropriate per drive media kind, the
//! optimization schedule, due computation, and run history.
//! Honesty rules are the point: SSDs get TRIM, never defrag;
//! spinning disks get defrag; removable/network/unknown media
//! get no automatic action with the reason stated. The model
//! plans; the integrator runs the actual trim/defrag through
//! the privileged helper and reports results back into history.
//! Dates are days since 1970-01-01 (the scheduler module owns
//! civil-date conversion).

pub const MAX_DRIVES: usize = 64;
pub const MAX_HISTORY: usize = 128;
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Ssd,
    Hdd,
    Removable,
    Network,
    Unknown,
}

impl MediaKind {
    pub fn slug(self) -> &'static str {
        match self {
            MediaKind::Ssd => "ssd",
            MediaKind::Hdd => "hdd",
            MediaKind::Removable => "removable",
            MediaKind::Network => "network",
            MediaKind::Unknown => "unknown",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Ssd => "Solid state drive",
            MediaKind::Hdd => "Hard disk drive",
            MediaKind::Removable => "Removable drive",
            MediaKind::Network => "Network drive",
            MediaKind::Unknown => "Unknown media",
        }
    }
    pub fn from_slug(s: &str) -> Option<MediaKind> {
        match s {
            "ssd" => Some(MediaKind::Ssd),
            "hdd" => Some(MediaKind::Hdd),
            "removable" => Some(MediaKind::Removable),
            "network" => Some(MediaKind::Network),
            "unknown" => Some(MediaKind::Unknown),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptimizeAction {
    /// SSD: discard unused blocks. Never defragment an SSD.
    Trim,
    /// HDD: consolidate fragmented files.
    Defrag,
    /// No automatic action; reason is user-visible.
    None(&'static str),
}

impl OptimizeAction {
    pub fn label(self) -> &'static str {
        match self {
            OptimizeAction::Trim => "Trim",
            OptimizeAction::Defrag => "Defragment",
            OptimizeAction::None(_) => "No action",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    /// Mount point or stable volume id.
    pub id: String,
    pub label: String,
    pub media: MediaKind,
    pub size_bytes: u64,
    /// Days since epoch of the last completed optimization.
    pub last_optimized_day: Option<i64>,
    /// Fragmentation percent when analyzed (HDD only); `None`
    /// means not analyzed — never invented.
    pub fragmentation_pct: Option<u8>,
    /// User opted this drive out of scheduled optimization.
    pub excluded: bool,
}

impl Drive {
    pub fn action(&self) -> OptimizeAction {
        match self.media {
            MediaKind::Ssd => OptimizeAction::Trim,
            MediaKind::Hdd => OptimizeAction::Defrag,
            MediaKind::Removable => {
                OptimizeAction::None("removable media is not optimized automatically")
            }
            MediaKind::Network => {
                OptimizeAction::None("network storage is optimized by its server")
            }
            MediaKind::Unknown => {
                OptimizeAction::None("media kind unknown; refusing to guess trim vs defrag")
            }
        }
    }

    /// Whether a manual "Optimize now" may be offered.
    pub fn manual_action(&self) -> OptimizeAction {
        self.action()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cadence {
    Weekly,
    Monthly,
}

impl Cadence {
    pub fn slug(self) -> &'static str {
        match self {
            Cadence::Weekly => "weekly",
            Cadence::Monthly => "monthly",
        }
    }
    pub fn from_slug(s: &str) -> Option<Cadence> {
        match s {
            "weekly" => Some(Cadence::Weekly),
            "monthly" => Some(Cadence::Monthly),
            _ => None,
        }
    }
    pub fn period_days(self) -> i64 {
        match self {
            Cadence::Weekly => 7,
            Cadence::Monthly => 30,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptimizeSchedule {
    pub enabled: bool,
    pub cadence: Cadence,
    /// HDDs below this fragmentation are skipped on schedule
    /// (manual optimize still allowed).
    pub defrag_min_fragmentation_pct: u8,
}

impl Default for OptimizeSchedule {
    fn default() -> Self {
        OptimizeSchedule {
            enabled: true,
            cadence: Cadence::Weekly,
            defrag_min_fragmentation_pct: 5,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DueDecision {
    Due(OptimizeAction),
    NotDue(&'static str),
}

/// Scheduled-optimization decision for one drive on `today`
/// (days since epoch).
pub fn due_decision(drive: &Drive, schedule: &OptimizeSchedule, today: i64) -> DueDecision {
    if !schedule.enabled {
        return DueDecision::NotDue("scheduled optimization is off");
    }
    if drive.excluded {
        return DueDecision::NotDue("drive excluded by user");
    }
    let action = drive.action();
    if let OptimizeAction::None(reason) = action {
        return DueDecision::NotDue(reason);
    }
    if action == OptimizeAction::Defrag {
        if let Some(pct) = drive.fragmentation_pct {
            if pct < schedule.defrag_min_fragmentation_pct {
                return DueDecision::NotDue("fragmentation below threshold");
            }
        }
    }
    match drive.last_optimized_day {
        None => DueDecision::Due(action),
        Some(last) if today - last >= schedule.cadence.period_days() => DueDecision::Due(action),
        Some(_) => DueDecision::NotDue("optimized recently"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub drive_id: String,
    pub day: i64,
    pub action: OptimizeAction,
    pub success: bool,
    /// Bytes trimmed / files moved, as reported by the helper;
    /// `None` when the helper did not report a figure.
    pub bytes_affected: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OptimizeSettings {
    pub schedule: OptimizeSchedule,
    pub drives: Vec<Drive>,
    pub history: Vec<HistoryEntry>,
}

impl OptimizeSettings {
    /// The scheduled plan for `today`: only drives that are due,
    /// with the action each would get.
    pub fn plan(&self, today: i64) -> Vec<(&Drive, OptimizeAction)> {
        self.drives
            .iter()
            .filter_map(|d| match due_decision(d, &self.schedule, today) {
                DueDecision::Due(action) => Some((d, action)),
                DueDecision::NotDue(_) => None,
            })
            .collect()
    }

    pub fn record(&mut self, entry: HistoryEntry) {
        if entry.success {
            if let Some(d) = self.drives.iter_mut().find(|d| d.id == entry.drive_id) {
                d.last_optimized_day = Some(entry.day);
                if entry.action == OptimizeAction::Defrag {
                    d.fragmentation_pct = Some(0);
                }
            }
        }
        self.history.push(entry);
        if self.history.len() > MAX_HISTORY {
            let excess = self.history.len() - MAX_HISTORY;
            self.history.drain(..excess);
        }
    }

    pub fn upsert_drive(&mut self, drive: Drive) -> bool {
        if let Some(d) = self.drives.iter_mut().find(|d| d.id == drive.id) {
            *d = drive;
            return true;
        }
        if self.drives.len() >= MAX_DRIVES {
            return false;
        }
        self.drives.push(drive);
        true
    }

    // -------------------------------------------------- text form

    pub fn to_text(&self) -> String {
        let mut lines = vec![
            format!("optimize.enabled={}", self.schedule.enabled),
            format!("optimize.cadence={}", self.schedule.cadence.slug()),
            format!(
                "optimize.defrag_min_fragmentation_pct={}",
                self.schedule.defrag_min_fragmentation_pct
            ),
        ];
        for d in &self.drives {
            lines.push(format!("drive.{}.media={}", esc_id(&d.id), d.media.slug()));
            lines.push(format!("drive.{}.label={}", esc_id(&d.id), esc(&d.label)));
            lines.push(format!(
                "drive.{}.size_bytes={}",
                esc_id(&d.id),
                d.size_bytes
            ));
            lines.push(format!("drive.{}.excluded={}", esc_id(&d.id), d.excluded));
            if let Some(day) = d.last_optimized_day {
                lines.push(format!("drive.{}.last_optimized_day={day}", esc_id(&d.id)));
            }
            if let Some(pct) = d.fragmentation_pct {
                lines.push(format!("drive.{}.fragmentation_pct={pct}", esc_id(&d.id)));
            }
        }
        lines.join("\n")
    }

    pub fn from_text(text: &str) -> OptimizeSettings {
        let mut s = OptimizeSettings::default();
        if text.len() > MAX_TEXT_BYTES {
            return s;
        }
        let mut order: Vec<String> = Vec::new();
        let mut fields: Vec<(String, String, String)> = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "optimize.enabled" => s.schedule.enabled = value.trim() == "true",
                "optimize.cadence" => {
                    if let Some(c) = Cadence::from_slug(value.trim()) {
                        s.schedule.cadence = c;
                    }
                }
                "optimize.defrag_min_fragmentation_pct" => {
                    if let Ok(n) = value.trim().parse::<u8>() {
                        s.schedule.defrag_min_fragmentation_pct = n.min(100);
                    }
                }
                _ => {
                    if let Some(rest) = key.strip_prefix("drive.") {
                        if let Some((id, field)) = rest.rsplit_once('.') {
                            let id = unesc(id);
                            if !order.contains(&id) {
                                order.push(id.clone());
                            }
                            fields.push((id, field.to_string(), unesc(value)));
                        }
                    }
                }
            }
        }
        for id in order {
            let get = |field: &str| {
                fields
                    .iter()
                    .find(|(i, f, _)| *i == id && f == field)
                    .map(|(_, _, v)| v.clone())
            };
            let Some(media) = get("media").and_then(|v| MediaKind::from_slug(&v)) else {
                continue;
            };
            let label = get("label").unwrap_or_else(|| id.clone());
            let size_bytes = get("size_bytes").and_then(|v| v.parse().ok()).unwrap_or(0);
            let last_optimized_day = get("last_optimized_day").and_then(|v| v.parse().ok());
            let fragmentation_pct = get("fragmentation_pct")
                .and_then(|v| v.parse::<u8>().ok())
                .map(|n| n.min(100));
            let excluded = get("excluded").map(|v| v == "true").unwrap_or(false);
            s.upsert_drive(Drive {
                label,
                id,
                media,
                size_bytes,
                last_optimized_day,
                fragmentation_pct,
                excluded,
            });
        }
        s
    }
}

fn esc(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\n', "%0A")
        .replace('\r', "%0D")
        .replace('\t', "%09")
        .replace('=', "%3D")
}

/// Drive ids are mount paths; dots in them would break the
/// `drive.<id>.<field>` key shape, so escape dots too.
fn esc_id(s: &str) -> String {
    esc(s).replace('.', "%2E")
}

fn unesc(s: &str) -> String {
    s.replace("%2E", ".")
        .replace("%3D", "=")
        .replace("%09", "\t")
        .replace("%0D", "\r")
        .replace("%0A", "\n")
        .replace("%25", "%")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(id: &str, media: MediaKind) -> Drive {
        Drive {
            id: id.into(),
            label: id.into(),
            media,
            size_bytes: 500_000_000_000,
            last_optimized_day: None,
            fragmentation_pct: None,
            excluded: false,
        }
    }

    #[test]
    fn action_by_media_kind_is_honest() {
        assert_eq!(drive("/", MediaKind::Ssd).action(), OptimizeAction::Trim);
        assert_eq!(
            drive("/data", MediaKind::Hdd).action(),
            OptimizeAction::Defrag
        );
        for media in [MediaKind::Removable, MediaKind::Network, MediaKind::Unknown] {
            assert!(matches!(
                drive("/x", media).action(),
                OptimizeAction::None(_)
            ));
        }
    }

    #[test]
    fn due_decisions() {
        let schedule = OptimizeSchedule::default();
        let today = 20_000;
        // Never optimized SSD is due for trim.
        assert_eq!(
            due_decision(&drive("/", MediaKind::Ssd), &schedule, today),
            DueDecision::Due(OptimizeAction::Trim)
        );
        // Optimized yesterday: not due on weekly cadence.
        let mut recent = drive("/", MediaKind::Ssd);
        recent.last_optimized_day = Some(today - 1);
        assert!(matches!(
            due_decision(&recent, &schedule, today),
            DueDecision::NotDue(_)
        ));
        // HDD under fragmentation threshold skipped on schedule.
        let mut hdd = drive("/data", MediaKind::Hdd);
        hdd.fragmentation_pct = Some(2);
        assert_eq!(
            due_decision(&hdd, &schedule, today),
            DueDecision::NotDue("fragmentation below threshold")
        );
        hdd.fragmentation_pct = Some(40);
        assert_eq!(
            due_decision(&hdd, &schedule, today),
            DueDecision::Due(OptimizeAction::Defrag)
        );
        // Excluded and schedule-off both win over due.
        let mut excluded = drive("/", MediaKind::Ssd);
        excluded.excluded = true;
        assert!(matches!(
            due_decision(&excluded, &schedule, today),
            DueDecision::NotDue(_)
        ));
        let off = OptimizeSchedule {
            enabled: false,
            ..schedule
        };
        assert!(matches!(
            due_decision(&drive("/", MediaKind::Ssd), &off, today),
            DueDecision::NotDue(_)
        ));
    }

    #[test]
    fn record_updates_drive_and_bounds_history() {
        let mut s = OptimizeSettings::default();
        s.upsert_drive(drive("/data", MediaKind::Hdd));
        s.record(HistoryEntry {
            drive_id: "/data".into(),
            day: 20_000,
            action: OptimizeAction::Defrag,
            success: true,
            bytes_affected: Some(1234),
        });
        assert_eq!(s.drives[0].last_optimized_day, Some(20_000));
        assert_eq!(s.drives[0].fragmentation_pct, Some(0));
        for i in 0..(MAX_HISTORY + 10) {
            s.record(HistoryEntry {
                drive_id: "/data".into(),
                day: 20_000 + i as i64,
                action: OptimizeAction::Defrag,
                success: false,
                bytes_affected: None,
            });
        }
        assert_eq!(s.history.len(), MAX_HISTORY);
    }

    #[test]
    fn text_round_trip_with_dotted_mount() {
        let mut s = OptimizeSettings::default();
        let mut d = drive("/mnt/data.disk", MediaKind::Ssd);
        d.label = "Data = fast".into();
        d.last_optimized_day = Some(19_999);
        s.upsert_drive(d);
        s.schedule.cadence = Cadence::Monthly;
        let back = OptimizeSettings::from_text(&s.to_text());
        assert_eq!(back.schedule, s.schedule);
        assert_eq!(back.drives, s.drives);
        assert!(!OptimizeSettings::default().to_text().is_empty());
    }
}

// ------------------------------------------------------------ native rows

impl OptimizeSettings {
    /// Native Settings rows. Scalar ids match the serialized
    /// text keys; drives render with the honest per-media action
    /// (SSD = TRIM, HDD = defrag, other media = no action with
    /// the reason).
    pub fn rows(&self) -> Vec<crate::settings::Row> {
        use crate::settings::{row_choice, row_info, row_stepper_pct, row_toggle};
        let mut rows = vec![
            row_toggle(
                "optimize.enabled",
                "Scheduled optimization",
                "Optimize drives on a schedule; stored preference until the privileged helper runs it",
                self.schedule.enabled,
            ),
            row_choice(
                "optimize.cadence",
                "Frequency",
                "How often scheduled optimization runs; stored preference",
                &[("weekly", "Weekly"), ("monthly", "Monthly")],
                self.schedule.cadence.slug(),
            ),
            row_stepper_pct(
                "optimize.defrag_min_fragmentation_pct",
                "Defragment threshold",
                "Hard disks below this fragmentation are skipped on schedule; stored preference",
                u16::from(self.schedule.defrag_min_fragmentation_pct),
            ),
            row_info(
                "optimize.drive_count",
                "Drives",
                "SSDs get TRIM, never defrag; removable/network/unknown media get no automatic action",
                format!("{} known", self.drives.len()),
            ),
        ];
        for drive in self.drives.iter().take(32) {
            let action = match drive.action() {
                OptimizeAction::Trim => "TRIM".to_string(),
                OptimizeAction::Defrag => match drive.fragmentation_pct {
                    Some(p) => format!("Defrag ({p}% fragmented)"),
                    None => "Defrag (not analyzed)".to_string(),
                },
                OptimizeAction::None(reason) => format!("No action: {reason}"),
            };
            rows.push(row_info(
                &format!("optimize.drive.{}", drive.id),
                &drive.label,
                drive.media.label(),
                if drive.excluded {
                    format!("{action}; excluded")
                } else {
                    action
                },
            ));
        }
        rows.push(row_info(
            "optimize.history_count",
            "Optimization history",
            "Completed runs reported back by the integrator",
            format!("{} runs", self.history.len()),
        ));
        rows
    }
}

#[cfg(test)]
mod rows_tests {
    use super::*;

    #[test]
    fn rows_keep_text_keys() {
        let rows = OptimizeSettings::default().rows();
        for id in [
            "optimize.enabled",
            "optimize.cadence",
            "optimize.defrag_min_fragmentation_pct",
        ] {
            assert!(rows.iter().any(|r| r.id == id), "missing {id}");
        }
    }
}
