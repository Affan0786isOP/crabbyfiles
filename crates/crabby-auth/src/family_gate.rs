//! Family-limits gate seam: a small tab-separated verdict file
//! written by the family-controls side and consulted by the
//! login/lock previews before an authentication attempt.
//!
//! Format (fixed key order, tab-separated, trailing newline):
//!
//! ```text
//! crabby-family-gate 2
//! child\t<name>
//! date\tYYYY-MM-DD
//! hour\t<0-23>
//! decision\tallowed|bedtime|screen-time-exhausted|category-blocked|no-profile
//! remaining-mins\t<N|none>
//! category\t<name|none>
//! writer-pid\t<N>
//! updated-epoch-secs\t<N>
//! ```
//!
//! Version 2 stamps the writer pid and publish epoch so a
//! reader can tell a live, refreshed verdict from an artefact
//! left by a dead session (see [`FamilyGate::freshness_at`]).
//! Version 1 files (no stamp lines) still parse as legacy;
//! their freshness is unknowable and judged by date/hour only.
//!
//! The parser is strict on purpose: this file decides whether a
//! child may sign in, so anything the writer did not exactly
//! produce — reordered or extra keys, leading zeros, a remaining
//! allowance on a blocked decision, a category on a non-category
//! decision — is refused whole rather than interpreted.
//!
//! SECURITY BOUNDARY: consulting this file does not make the
//! previews log anyone in or lock any session (they still do
//! neither). It only lets the model refuse an attempt with the
//! family-limits reason. A stale blocking verdict fails closed
//! (see [`GateVerdict::blocks_login`]); a missing/unreadable
//! file is the caller's choice to treat as "no gate", which the
//! preview binaries do with a printed warning.

use std::io::Read;
use std::path::Path;

/// Gate files are a few hundred bytes; anything larger is
/// corrupt or forged and refused whole.
pub const MAX_FAMILY_GATE_BYTES: usize = 4096;
/// Child/category names are capped at 64 bytes, no control chars.
pub const MAX_GATE_NAME_BYTES: usize = 64;

const HEADER_V1: &str = "crabby-family-gate 1";
const HEADER_V2: &str = "crabby-family-gate 2";
/// How far ahead of the reader clock a stamp may be before it
/// is clock skew rather than a fresh verdict.
pub const MAX_GATE_CLOCK_SKEW_SECS: u64 = 120;
/// Age past which a stamped verdict is unrefreshed. The
/// session loop republishes at least every
/// [`GATE_REFRESH_SECS`], so this is several missed refreshes.
pub const MAX_FAMILY_GATE_AGE_SECS: u64 = 600;
/// Writer refresh cadence for an unchanged verdict.
pub const GATE_REFRESH_SECS: u64 = 120;
const KEYS: [&str; 6] = [
    "child",
    "date",
    "hour",
    "decision",
    "remaining-mins",
    "category",
];
const STAMP_KEYS: [&str; 2] = ["writer-pid", "updated-epoch-secs"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateDecision {
    Allowed,
    Bedtime,
    ScreenTimeExhausted,
    CategoryBlocked,
    NoProfile,
}

impl GateDecision {
    /// The exact token used in the seam file.
    pub fn as_str(self) -> &'static str {
        match self {
            GateDecision::Allowed => "allowed",
            GateDecision::Bedtime => "bedtime",
            GateDecision::ScreenTimeExhausted => "screen-time-exhausted",
            GateDecision::CategoryBlocked => "category-blocked",
            GateDecision::NoProfile => "no-profile",
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        Some(match token {
            "allowed" => GateDecision::Allowed,
            "bedtime" => GateDecision::Bedtime,
            "screen-time-exhausted" => GateDecision::ScreenTimeExhausted,
            "category-blocked" => GateDecision::CategoryBlocked,
            "no-profile" => GateDecision::NoProfile,
            _ => return None,
        })
    }

    /// True for decisions that refuse sign-in. `Allowed` and
    /// `NoProfile` (no family profile for this child) do not.
    pub fn is_blocking(self) -> bool {
        matches!(
            self,
            GateDecision::Bedtime
                | GateDecision::ScreenTimeExhausted
                | GateDecision::CategoryBlocked
        )
    }
}

/// One parsed gate file: the verdict for `child` at `date`/`hour`
/// (local civil time at the writer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FamilyGate {
    pub child: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    /// Local hour, 0..=23.
    pub hour: u8,
    pub decision: GateDecision,
    /// Screen-time minutes left. Only meaningful (and only
    /// present) for `Allowed`; `None` there means unlimited.
    pub remaining_mins: Option<u32>,
    /// Blocked category name; present iff `CategoryBlocked`.
    pub category: Option<String>,
    /// Publishing process (v2 only; `None` for legacy v1).
    pub writer_pid: Option<u32>,
    /// Publish time, epoch seconds (v2 only).
    pub updated_epoch_secs: Option<u64>,
}

/// Freshness of a stamped verdict at a reader instant.
/// Precedence: clock skew, then stale age, then writer-gone,
/// so an old artefact is stale even if its pid was reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateFreshness {
    /// Legacy v1 file: no stamp, freshness unknowable.
    Legacy,
    /// Stamped, within skew/age bounds, writer alive (or
    /// liveness unknowable on this platform).
    Live { age_secs: u64 },
    /// Stamped and within age bounds, but the writer process
    /// is gone: a one-shot snapshot, usable until it ages out.
    WriterGone { age_secs: u64 },
    /// Stamp is more than [`MAX_GATE_CLOCK_SKEW_SECS`] ahead
    /// of the reader clock: not a trustworthy "now".
    ClockSkew,
    /// Stamp is older than the caller's max age: the verdict
    /// has not been refreshed and must not be trusted fresh.
    StaleAge { age_secs: u64 },
}

impl GateFreshness {
    pub fn token(self) -> &'static str {
        match self {
            GateFreshness::Legacy => "legacy",
            GateFreshness::Live { .. } => "live",
            GateFreshness::WriterGone { .. } => "writer-gone",
            GateFreshness::ClockSkew => "clock-skew",
            GateFreshness::StaleAge { .. } => "stale-age",
        }
    }
    /// True when the stamp cannot support a fresh verdict.
    pub fn unrefreshed(self) -> bool {
        matches!(
            self,
            GateFreshness::ClockSkew | GateFreshness::StaleAge { .. }
        )
    }
}

/// The gate consulted for a specific child at a specific local
/// date/hour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateVerdict {
    /// Fresh `allowed` verdict.
    Allowed { remaining_mins: Option<u32> },
    /// Fresh blocking verdict.
    Blocked(GateDecision),
    /// The file is for this child but a different date/hour, so
    /// it no longer describes "now". `was_blocking` remembers
    /// whether the stale verdict refused sign-in.
    Stale { was_blocking: bool },
    /// The file is for a different child, or says this child
    /// has no family profile: family limits do not apply.
    NoProfile,
}

impl GateVerdict {
    /// Fail-closed rule: a fresh block refuses, and so does a
    /// stale verdict that was blocking (the limits may still be
    /// in effect; only a fresh verdict can lift them). A stale
    /// `allowed`, a fresh `allowed` and `NoProfile` never block.
    pub fn blocks_login(self) -> bool {
        matches!(
            self,
            GateVerdict::Blocked(_) | GateVerdict::Stale { was_blocking: true }
        )
    }

    /// Human reason for a blocking verdict, for the login/lock
    /// announcement. No child name: whoever is at the keyboard
    /// already selected the account.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            GateVerdict::Blocked(GateDecision::Bedtime) => {
                Some("It's bedtime. Family limits pause sign-in until morning.")
            }
            GateVerdict::Blocked(GateDecision::ScreenTimeExhausted) => {
                Some("Screen time is used up for today. Family limits pause sign-in.")
            }
            GateVerdict::Blocked(GateDecision::CategoryBlocked) => {
                Some("This category is blocked by family limits right now.")
            }
            GateVerdict::Stale { was_blocking: true } => Some(
                "Family limits were in effect at the last check and have not been \
                 refreshed, so sign-in stays paused. Ask a parent to review the limits.",
            ),
            _ => None,
        }
    }
}

impl FamilyGate {
    /// Consult the gate for `child` at local `date`
    /// (`YYYY-MM-DD`) and `hour` (0..=23).
    pub fn evaluate(&self, child: &str, date: &str, hour: u8) -> GateVerdict {
        if child != self.child || self.decision == GateDecision::NoProfile {
            return GateVerdict::NoProfile;
        }
        if date != self.date || hour != self.hour {
            return GateVerdict::Stale {
                was_blocking: self.decision.is_blocking(),
            };
        }
        match self.decision {
            GateDecision::Allowed => GateVerdict::Allowed {
                remaining_mins: self.remaining_mins,
            },
            decision => GateVerdict::Blocked(decision),
        }
    }

    pub fn is_stamped(&self) -> bool {
        self.writer_pid.is_some() && self.updated_epoch_secs.is_some()
    }

    /// Freshness at `now_epoch_secs`, with writer liveness
    /// supplied by the caller (tests, other platforms).
    pub fn freshness_at_with(
        &self,
        now_epoch_secs: i64,
        max_age_secs: Option<u64>,
        pid_alive: impl Fn(u32) -> bool,
    ) -> GateFreshness {
        let (Some(pid), Some(updated)) = (self.writer_pid, self.updated_epoch_secs) else {
            return GateFreshness::Legacy;
        };
        if updated > now_epoch_secs.max(0) as u64 + MAX_GATE_CLOCK_SKEW_SECS {
            return GateFreshness::ClockSkew;
        }
        let age_secs = (now_epoch_secs.max(0) as u64).saturating_sub(updated);
        if let Some(max_age) = max_age_secs {
            if age_secs > max_age {
                return GateFreshness::StaleAge { age_secs };
            }
        }
        if pid_alive(pid) {
            GateFreshness::Live { age_secs }
        } else {
            GateFreshness::WriterGone { age_secs }
        }
    }

    /// Freshness using OS pid liveness (`/proc` on Linux;
    /// elsewhere liveness is unknowable and treated as live,
    /// so age/skew remain the guards there). Pid reuse can
    /// make a dead writer look live; the age bound is the
    /// backstop, which is why stale-age outranks writer-gone.
    pub fn freshness_at(&self, now_epoch_secs: i64, max_age_secs: Option<u64>) -> GateFreshness {
        self.freshness_at_with(now_epoch_secs, max_age_secs, pid_alive)
    }

    /// [`Self::evaluate`] plus stamp freshness: a stamped
    /// verdict that is clock-skewed or older than
    /// `max_age_secs` is unrefreshed and fails closed as
    /// `Stale { was_blocking: true }` even when it said
    /// `allowed` (limits may have tightened since). Legacy
    /// v1 and writer-gone-but-young snapshots keep the
    /// date/hour verdict. Other-child/no-profile never block.
    pub fn evaluate_at(
        &self,
        child: &str,
        date: &str,
        hour: u8,
        now_epoch_secs: i64,
        max_age_secs: Option<u64>,
    ) -> GateVerdict {
        let verdict = self.evaluate(child, date, hour);
        if verdict == GateVerdict::NoProfile {
            return verdict;
        }
        if self
            .freshness_at(now_epoch_secs, max_age_secs)
            .unrefreshed()
        {
            return GateVerdict::Stale { was_blocking: true };
        }
        verdict
    }
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FamilyGateError {
    /// Larger than [`MAX_FAMILY_GATE_BYTES`].
    TooLarge,
    /// First line is neither `crabby-family-gate 1` nor `2`.
    BadHeader,
    /// Not exactly the header plus the key lines in order
    /// (six for v1, eight for v2), or no trailing newline.
    BadStructure,
    /// Child name empty, over 64 bytes, or has control/format
    /// characters.
    BadChild,
    /// Date is not `YYYY-MM-DD` with month 01-12, day 01-31.
    BadDate,
    /// Hour is not canonical decimal 0-23.
    BadHour,
    /// Decision token is not one of the five contract tokens.
    BadDecision,
    /// Remaining-mins is neither `none` nor canonical decimal,
    /// or a number appears on a non-`allowed` decision.
    BadRemainingMins,
    /// Category is malformed, missing on `category-blocked`,
    /// or present on any other decision.
    BadCategory,
    /// V2 writer-pid is not canonical decimal >= 1.
    BadWriterPid,
    /// V2 updated-epoch-secs is not canonical decimal.
    BadUpdatedEpoch,
}

impl std::fmt::Display for FamilyGateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let msg = match self {
            FamilyGateError::TooLarge => "family gate file is too large",
            FamilyGateError::BadHeader => "family gate header is not 'crabby-family-gate 1' or '2'",
            FamilyGateError::BadStructure => {
                "family gate file is not the header plus its key lines in order"
            }
            FamilyGateError::BadChild => "family gate child name is invalid",
            FamilyGateError::BadDate => "family gate date is not YYYY-MM-DD",
            FamilyGateError::BadHour => "family gate hour is not 0-23",
            FamilyGateError::BadDecision => "family gate decision token is unknown",
            FamilyGateError::BadRemainingMins => "family gate remaining-mins is invalid",
            FamilyGateError::BadCategory => "family gate category is invalid",
            FamilyGateError::BadWriterPid => "family gate writer-pid is invalid",
            FamilyGateError::BadUpdatedEpoch => "family gate updated-epoch-secs is invalid",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for FamilyGateError {}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_GATE_NAME_BYTES
        && !name
            .chars()
            .any(|c| c.is_control() || crate::is_format_spoof(c))
}

/// Canonical decimal: digits only, no leading zeros except `0`
/// itself, no sign, fits `u32`.
fn parse_canonical_u32(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    s.parse().ok()
}

fn parse_canonical_u64(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    s.parse().ok()
}

fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| {
        range
            .clone()
            .all(|i| b[i].is_ascii_digit())
            .then(|| s[range].parse::<u32>().ok())
            .flatten()
    };
    let (Some(_year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// Parse a gate file's text strictly per the contract.
pub fn parse_family_gate(text: &str) -> Result<FamilyGate, FamilyGateError> {
    if text.len() > MAX_FAMILY_GATE_BYTES {
        return Err(FamilyGateError::TooLarge);
    }
    // Trailing newline is part of the format; a missing one (or
    // CRLF, whose '\r' then fails the exact matches below) is a
    // truncated/foreign file, not a verdict.
    let Some(body) = text.strip_suffix('\n') else {
        return Err(FamilyGateError::BadStructure);
    };
    let lines: Vec<&str> = body.split('\n').collect();
    let stamped = match lines.first().copied() {
        Some(HEADER_V1) => false,
        Some(HEADER_V2) => true,
        _ if lines.len() == KEYS.len() + 1 || lines.len() == KEYS.len() + STAMP_KEYS.len() + 1 => {
            return Err(FamilyGateError::BadHeader);
        }
        _ => return Err(FamilyGateError::BadStructure),
    };
    let keys: Vec<&str> = if stamped {
        KEYS.iter().chain(STAMP_KEYS.iter()).copied().collect()
    } else {
        KEYS.to_vec()
    };
    if lines.len() != keys.len() + 1 {
        return Err(FamilyGateError::BadStructure);
    }
    let mut values = vec![""; keys.len()];
    for (i, key) in keys.iter().enumerate() {
        let Some((found, value)) = lines[i + 1].split_once('\t') else {
            return Err(FamilyGateError::BadStructure);
        };
        if found != *key {
            return Err(FamilyGateError::BadStructure);
        }
        values[i] = value;
    }
    let [child, date, hour, decision, remaining, category] = [
        values[0], values[1], values[2], values[3], values[4], values[5],
    ];
    let (writer_pid, updated_epoch_secs) = if stamped {
        let pid = parse_canonical_u32(values[6])
            .filter(|pid| *pid >= 1)
            .ok_or(FamilyGateError::BadWriterPid)?;
        let updated = parse_canonical_u64(values[7]).ok_or(FamilyGateError::BadUpdatedEpoch)?;
        (Some(pid), Some(updated))
    } else {
        (None, None)
    };

    if !valid_name(child) {
        return Err(FamilyGateError::BadChild);
    }
    if !valid_date(date) {
        return Err(FamilyGateError::BadDate);
    }
    let hour = parse_canonical_u32(hour)
        .filter(|h| *h <= 23)
        .ok_or(FamilyGateError::BadHour)? as u8;
    let decision = GateDecision::from_token(decision).ok_or(FamilyGateError::BadDecision)?;

    let remaining_mins = if remaining == "none" {
        None
    } else {
        Some(parse_canonical_u32(remaining).ok_or(FamilyGateError::BadRemainingMins)?)
    };
    // A number only for `allowed` (where `none` means
    // unlimited); every other decision must say `none`.
    if decision != GateDecision::Allowed && remaining_mins.is_some() {
        return Err(FamilyGateError::BadRemainingMins);
    }

    let category = if decision == GateDecision::CategoryBlocked {
        if category == "none" || !valid_name(category) {
            return Err(FamilyGateError::BadCategory);
        }
        Some(category.to_string())
    } else {
        if category != "none" {
            return Err(FamilyGateError::BadCategory);
        }
        None
    };

    Ok(FamilyGate {
        child: child.to_string(),
        date: date.to_string(),
        hour,
        decision,
        remaining_mins,
        category,
        writer_pid,
        updated_epoch_secs,
    })
}

/// Load and parse a gate file with a guarded, bounded read:
/// no-follow, non-blocking open (a symlink is refused, a fifo
/// refuses instead of blocking), regular files only, at most
/// [`MAX_FAMILY_GATE_BYTES`] bytes, strict UTF-8. The same
/// house pattern as the login/lock prefs readers; on non-Unix
/// the open has no no-follow flag, so only the regular-file and
/// size checks apply there.
pub fn load_family_gate(path: &Path) -> std::io::Result<FamilyGate> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW | O_NONBLOCK raw values (no libc dep):
        // Linux/Android vs macOS/BSD, as in crabby-login persist.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let flags = 0o400000 | 0o4000;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let flags = 0x0100 | 0x0004;
        options.custom_flags(flags);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "family gate path is not a regular file",
        ));
    }
    // Read cap+1 bytes so oversize is proven, not truncated
    // into a parseable prefix.
    let mut buf = Vec::new();
    file.take(MAX_FAMILY_GATE_BYTES as u64 + 1)
        .read_to_end(&mut buf)?;
    if buf.len() > MAX_FAMILY_GATE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            FamilyGateError::TooLarge,
        ));
    }
    let text = String::from_utf8(buf).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "family gate file is not UTF-8",
        )
    })?;
    parse_family_gate(&text).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate_text(
        child: &str,
        date: &str,
        hour: &str,
        decision: &str,
        remaining: &str,
        category: &str,
    ) -> String {
        format!(
            "crabby-family-gate 1\nchild\t{child}\ndate\t{date}\nhour\t{hour}\n\
             decision\t{decision}\nremaining-mins\t{remaining}\ncategory\t{category}\n"
        )
    }

    fn valid(decision: &str, remaining: &str, category: &str) -> String {
        gate_text("roshan", "2026-12-18", "21", decision, remaining, category)
    }

    #[test]
    fn parses_every_decision() {
        let g = parse_family_gate(&valid("allowed", "45", "none")).unwrap();
        assert_eq!(
            g,
            FamilyGate {
                child: "roshan".into(),
                date: "2026-12-18".into(),
                hour: 21,
                decision: GateDecision::Allowed,
                remaining_mins: Some(45),
                category: None,
                writer_pid: None,
                updated_epoch_secs: None,
            }
        );
        // Allowed + none = unlimited.
        let g = parse_family_gate(&valid("allowed", "none", "none")).unwrap();
        assert_eq!(g.remaining_mins, None);
        // Allowed + 0 is a number like any other.
        assert_eq!(
            parse_family_gate(&valid("allowed", "0", "none"))
                .unwrap()
                .remaining_mins,
            Some(0)
        );
        for (token, decision) in [
            ("bedtime", GateDecision::Bedtime),
            ("screen-time-exhausted", GateDecision::ScreenTimeExhausted),
            ("no-profile", GateDecision::NoProfile),
        ] {
            let g = parse_family_gate(&valid(token, "none", "none")).unwrap();
            assert_eq!(g.decision, decision);
            assert_eq!(g.decision.as_str(), token);
            assert_eq!(g.remaining_mins, None);
            assert_eq!(g.category, None);
        }
        let g = parse_family_gate(&valid("category-blocked", "none", "games")).unwrap();
        assert_eq!(g.decision, GateDecision::CategoryBlocked);
        assert_eq!(g.category.as_deref(), Some("games"));
        assert_eq!(GateDecision::Allowed.as_str(), "allowed");
        assert_eq!(GateDecision::CategoryBlocked.as_str(), "category-blocked");
    }

    #[test]
    fn refuses_structure_violations() {
        let good = valid("allowed", "45", "none");
        // Missing trailing newline, extra blank line, extra line.
        assert_eq!(
            parse_family_gate(good.trim_end_matches('\n')),
            Err(FamilyGateError::BadStructure)
        );
        assert_eq!(
            parse_family_gate(&format!("{good}\n")),
            Err(FamilyGateError::BadStructure)
        );
        assert_eq!(
            parse_family_gate(&format!("{good}extra\tline\n")),
            Err(FamilyGateError::BadStructure)
        );
        // Missing a line.
        let missing = good.replace("hour\t21\n", "");
        assert_eq!(
            parse_family_gate(&missing),
            Err(FamilyGateError::BadStructure)
        );
        // Reordered keys.
        let reordered = gate_text("roshan", "2026-12-18", "21", "allowed", "45", "none").replace(
            "child\troshan\ndate\t2026-12-18",
            "date\t2026-12-18\nchild\troshan",
        );
        assert_eq!(
            parse_family_gate(&reordered),
            Err(FamilyGateError::BadStructure)
        );
        // Space instead of tab, wrong key spelling.
        assert_eq!(
            parse_family_gate(&good.replace("child\t", "child ")),
            Err(FamilyGateError::BadStructure)
        );
        assert_eq!(
            parse_family_gate(&good.replace("remaining-mins", "remaining")),
            Err(FamilyGateError::BadStructure)
        );
        // CRLF is not the format.
        assert!(parse_family_gate(&good.replace('\n', "\r\n")).is_err());
        // Empty / header only.
        assert_eq!(parse_family_gate(""), Err(FamilyGateError::BadStructure));
        assert_eq!(
            parse_family_gate("crabby-family-gate 1\n"),
            Err(FamilyGateError::BadStructure)
        );
        // Header variants.
        for header in [
            "crabby-family-gate 3",
            "crabby-family-gate",
            "crabby-family-gate 1 ",
            "CRABBY-FAMILY-GATE 1",
        ] {
            let text = good.replacen("crabby-family-gate 1", header, 1);
            assert_eq!(
                parse_family_gate(&text),
                Err(FamilyGateError::BadHeader),
                "{header:?}"
            );
        }
        // Oversize, even with a valid prefix.
        let big = format!("{good}{}", "x".repeat(MAX_FAMILY_GATE_BYTES));
        assert_eq!(parse_family_gate(&big), Err(FamilyGateError::TooLarge));
    }

    #[test]
    fn refuses_bad_child_and_category_names() {
        for child in ["", "a\tb", "evil\u{202e}name", "zero\u{200b}width"] {
            assert_eq!(
                parse_family_gate(&gate_text(
                    child,
                    "2026-12-18",
                    "21",
                    "allowed",
                    "45",
                    "none"
                )),
                Err(FamilyGateError::BadChild),
                "{child:?}"
            );
        }
        let long = "x".repeat(MAX_GATE_NAME_BYTES + 1);
        assert_eq!(
            parse_family_gate(&gate_text(
                &long,
                "2026-12-18",
                "21",
                "allowed",
                "45",
                "none"
            )),
            Err(FamilyGateError::BadChild)
        );
        // Exactly 64 bytes is fine, including multibyte at cap.
        let at_cap = "x".repeat(MAX_GATE_NAME_BYTES);
        assert!(parse_family_gate(&gate_text(
            &at_cap,
            "2026-12-18",
            "21",
            "allowed",
            "45",
            "none"
        ))
        .is_ok());
        // Category: required (and not "none") iff category-blocked.
        assert_eq!(
            parse_family_gate(&valid("category-blocked", "none", "none")),
            Err(FamilyGateError::BadCategory)
        );
        assert_eq!(
            parse_family_gate(&valid("category-blocked", "none", "")),
            Err(FamilyGateError::BadCategory)
        );
        assert_eq!(
            parse_family_gate(&valid("category-blocked", "none", &long)),
            Err(FamilyGateError::BadCategory)
        );
        for decision in ["allowed", "bedtime", "screen-time-exhausted", "no-profile"] {
            assert_eq!(
                parse_family_gate(&valid(decision, "none", "games")),
                Err(FamilyGateError::BadCategory),
                "{decision} must not carry a category"
            );
        }
    }

    #[test]
    fn refuses_bad_date_hour_decision_remaining() {
        for date in [
            "2026-13-01",
            "2026-00-01",
            "2026-12-32",
            "2026-12-00",
            "2026-1-18",
            "26-12-18",
            "2026/12/18",
            "20261218",
            "abcd-12-18",
            "",
        ] {
            assert_eq!(
                parse_family_gate(&gate_text("roshan", date, "21", "allowed", "45", "none")),
                Err(FamilyGateError::BadDate),
                "{date:?}"
            );
        }
        for hour in ["24", "99", "07", "00", "-1", "+7", " 7", "7 ", "", "7.0"] {
            assert_eq!(
                parse_family_gate(&gate_text(
                    "roshan",
                    "2026-12-18",
                    hour,
                    "allowed",
                    "45",
                    "none"
                )),
                Err(FamilyGateError::BadHour),
                "{hour:?}"
            );
        }
        for hour in ["0", "9", "23"] {
            assert!(parse_family_gate(&gate_text(
                "roshan",
                "2026-12-18",
                hour,
                "allowed",
                "45",
                "none"
            ))
            .is_ok());
        }
        for decision in ["", "Allowed", "blocked", "screen_time_exhausted", "none"] {
            assert_eq!(
                parse_family_gate(&valid(decision, "none", "none")),
                Err(FamilyGateError::BadDecision),
                "{decision:?}"
            );
        }
        for remaining in [
            "045",
            "00",
            "-5",
            "+5",
            " 5",
            "5 ",
            "",
            "1.5",
            "99999999999999999999",
        ] {
            assert_eq!(
                parse_family_gate(&valid("allowed", remaining, "none")),
                Err(FamilyGateError::BadRemainingMins),
                "{remaining:?}"
            );
        }
        // A number on any non-allowed decision is refused.
        for decision in ["bedtime", "screen-time-exhausted", "no-profile"] {
            assert_eq!(
                parse_family_gate(&valid(decision, "45", "none")),
                Err(FamilyGateError::BadRemainingMins),
                "{decision}"
            );
        }
        assert_eq!(
            parse_family_gate(&valid("category-blocked", "45", "games")),
            Err(FamilyGateError::BadRemainingMins)
        );
    }

    #[test]
    fn evaluate_matrix() {
        let allowed = parse_family_gate(&valid("allowed", "45", "none")).unwrap();
        assert_eq!(
            allowed.evaluate("roshan", "2026-12-18", 21),
            GateVerdict::Allowed {
                remaining_mins: Some(45)
            }
        );
        // Child mismatch: limits do not apply to someone else.
        assert_eq!(
            allowed.evaluate("family", "2026-12-18", 21),
            GateVerdict::NoProfile
        );
        // Stale allowed does not block.
        for (date, hour) in [("2026-12-17", 21), ("2026-12-18", 20), ("2026-12-19", 0)] {
            let v = allowed.evaluate("roshan", date, hour);
            assert_eq!(
                v,
                GateVerdict::Stale {
                    was_blocking: false
                }
            );
            assert!(!v.blocks_login());
            assert_eq!(v.reason(), None);
        }

        for (token, category, decision) in [
            ("bedtime", "none", GateDecision::Bedtime),
            (
                "screen-time-exhausted",
                "none",
                GateDecision::ScreenTimeExhausted,
            ),
            ("category-blocked", "games", GateDecision::CategoryBlocked),
        ] {
            let gate = parse_family_gate(&valid(token, "none", category)).unwrap();
            let fresh = gate.evaluate("roshan", "2026-12-18", 21);
            assert_eq!(fresh, GateVerdict::Blocked(decision));
            assert!(fresh.blocks_login());
            assert!(fresh.reason().is_some());
            // Stale blocking fails closed.
            let stale = gate.evaluate("roshan", "2026-12-18", 22);
            assert_eq!(stale, GateVerdict::Stale { was_blocking: true });
            assert!(stale.blocks_login());
            assert!(stale.reason().is_some());
            // ...but never for a different child.
            assert_eq!(
                gate.evaluate("family", "2026-12-18", 21),
                GateVerdict::NoProfile
            );
        }

        let no_profile = parse_family_gate(&valid("no-profile", "none", "none")).unwrap();
        for (date, hour) in [("2026-12-18", 21), ("2020-01-01", 0)] {
            let v = no_profile.evaluate("roshan", date, hour);
            assert_eq!(v, GateVerdict::NoProfile);
            assert!(!v.blocks_login());
            assert_eq!(v.reason(), None);
        }
        assert!(!GateVerdict::Allowed {
            remaining_mins: None
        }
        .blocks_login());
    }

    #[test]
    fn reasons_are_human_and_distinct() {
        let bedtime = GateVerdict::Blocked(GateDecision::Bedtime)
            .reason()
            .unwrap();
        let screen = GateVerdict::Blocked(GateDecision::ScreenTimeExhausted)
            .reason()
            .unwrap();
        let category = GateVerdict::Blocked(GateDecision::CategoryBlocked)
            .reason()
            .unwrap();
        assert!(bedtime.contains("bedtime"));
        assert!(screen.contains("Screen time"));
        assert!(category.contains("category"));
        assert!(bedtime != screen && screen != category && bedtime != category);
    }

    fn stamped_text(decision: &str, remaining: &str, pid: &str, updated: &str) -> String {
        format!(
            "crabby-family-gate 2\nchild\troshan\ndate\t2026-12-18\nhour\t21\n\
             decision\t{decision}\nremaining-mins\t{remaining}\ncategory\tnone\n\
             writer-pid\t{pid}\nupdated-epoch-secs\t{updated}\n"
        )
    }

    #[test]
    fn v2_stamp_parses_and_refuses_bad_stamp() {
        let g = parse_family_gate(&stamped_text("allowed", "45", "4242", "1000000")).unwrap();
        assert!(g.is_stamped());
        assert_eq!(g.writer_pid, Some(4242));
        assert_eq!(g.updated_epoch_secs, Some(1_000_000));
        for pid in ["0", "042", "-1", "", "99999999999999999999"] {
            assert_eq!(
                parse_family_gate(&stamped_text("allowed", "45", pid, "1000000")),
                Err(FamilyGateError::BadWriterPid),
                "{pid:?}"
            );
        }
        for updated in ["0100", "-1", "", "99999999999999999999999999"] {
            assert_eq!(
                parse_family_gate(&stamped_text("allowed", "45", "42", updated)),
                Err(FamilyGateError::BadUpdatedEpoch),
                "{updated:?}"
            );
        }
        // V2 header with v1 body and vice versa are structure errors.
        let v1 = valid("allowed", "45", "none");
        assert_eq!(
            parse_family_gate(&v1.replacen("crabby-family-gate 1", "crabby-family-gate 2", 1)),
            Err(FamilyGateError::BadStructure)
        );
        let v2 = stamped_text("allowed", "45", "42", "1000000");
        assert_eq!(
            parse_family_gate(&v2.replacen("crabby-family-gate 2", "crabby-family-gate 1", 1)),
            Err(FamilyGateError::BadStructure)
        );
        // Legacy v1 is unstamped.
        assert!(!parse_family_gate(&v1).unwrap().is_stamped());
    }

    #[test]
    fn freshness_matrix_and_evaluate_at_fails_closed() {
        let g = parse_family_gate(&stamped_text("allowed", "45", "4242", "1000000")).unwrap();
        let alive = |_| true;
        let dead = |_| false;
        assert_eq!(
            g.freshness_at_with(1_000_100, Some(600), alive),
            GateFreshness::Live { age_secs: 100 }
        );
        assert_eq!(
            g.freshness_at_with(1_000_100, Some(600), dead),
            GateFreshness::WriterGone { age_secs: 100 }
        );
        // Age == max is live; past it stale even if pid alive/reused.
        assert_eq!(
            g.freshness_at_with(1_000_600, Some(600), alive),
            GateFreshness::Live { age_secs: 600 }
        );
        assert_eq!(
            g.freshness_at_with(1_000_601, Some(600), alive),
            GateFreshness::StaleAge { age_secs: 601 }
        );
        // No max age: old but writer-alive is live.
        assert_eq!(
            g.freshness_at_with(2_000_000, None, alive),
            GateFreshness::Live {
                age_secs: 1_000_000
            }
        );
        // Skew tolerance boundary.
        assert_eq!(
            g.freshness_at_with(1_000_000 - 120, Some(600), alive),
            GateFreshness::Live { age_secs: 0 }
        );
        assert_eq!(
            g.freshness_at_with(1_000_000 - 121, Some(600), alive),
            GateFreshness::ClockSkew
        );
        assert_eq!(GateFreshness::ClockSkew.token(), "clock-skew");
        assert!(GateFreshness::StaleAge { age_secs: 1 }.unrefreshed());
        assert!(!GateFreshness::WriterGone { age_secs: 1 }.unrefreshed());

        // evaluate_at: fresh allowed passes, unrefreshed allowed blocks.
        let fresh = g.evaluate_at("roshan", "2026-12-18", 21, 1_000_100, Some(600));
        assert_eq!(
            fresh,
            GateVerdict::Allowed {
                remaining_mins: Some(45)
            }
        );
        let stale = g.evaluate_at("roshan", "2026-12-18", 21, 1_000_601, Some(600));
        assert_eq!(stale, GateVerdict::Stale { was_blocking: true });
        assert!(stale.blocks_login());
        assert!(stale.reason().is_some());
        let skewed = g.evaluate_at("roshan", "2026-12-18", 21, 999_000, Some(600));
        assert_eq!(skewed, GateVerdict::Stale { was_blocking: true });
        // Other child never blocks, however stale the stamp.
        assert_eq!(
            g.evaluate_at("family", "2026-12-18", 21, 2_000_000, Some(600)),
            GateVerdict::NoProfile
        );
        // Legacy v1 keeps date/hour semantics at any epoch.
        let legacy = parse_family_gate(&valid("allowed", "45", "none")).unwrap();
        assert_eq!(
            legacy.freshness_at(2_000_000, Some(600)),
            GateFreshness::Legacy
        );
        assert_eq!(
            legacy.evaluate_at("roshan", "2026-12-18", 21, 2_000_000, Some(600)),
            GateVerdict::Allowed {
                remaining_mins: Some(45)
            }
        );
    }

    // ----- load guards -----

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "crabby-family-gate-test-{}-{tag}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn load_round_trip_and_refusals() {
        let dir = temp_dir("load");
        let path = dir.join("gate.txt");
        std::fs::write(&path, valid("bedtime", "none", "none")).unwrap();
        let gate = load_family_gate(&path).unwrap();
        assert_eq!(gate.decision, GateDecision::Bedtime);

        // Missing file and directory refuse.
        assert!(load_family_gate(&dir.join("absent.txt")).is_err());
        assert!(load_family_gate(&dir).is_err());

        // Garbage and non-UTF8 refuse.
        std::fs::write(&path, "not a gate\n").unwrap();
        assert!(load_family_gate(&path).is_err());
        std::fs::write(&path, [0xff, 0xfe, b'\n']).unwrap();
        assert!(load_family_gate(&path).is_err());

        // Oversize refuses and leaves the file untouched.
        let big = format!("{}{}", valid("allowed", "45", "none"), "x".repeat(8192));
        std::fs::write(&path, &big).unwrap();
        assert!(load_family_gate(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), big);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn load_refuses_symlink_and_fifo_victim_intact() {
        let dir = temp_dir("guards");
        let victim = dir.join("victim.txt");
        let victim_text = valid("allowed", "45", "none");
        std::fs::write(&victim, &victim_text).unwrap();
        let link = dir.join("gate-link.txt");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(load_family_gate(&link).is_err(), "symlink refused");
        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            victim_text,
            "victim intact"
        );

        let fifo = dir.join("gate-fifo");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo available on unix test hosts");
        assert!(status.success());
        // Must refuse, not block waiting for a writer.
        assert!(load_family_gate(&fifo).is_err(), "fifo refused");
        std::fs::remove_dir_all(&dir).ok();
    }
}
