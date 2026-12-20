//! RFC 9073 `PARTICIPANT` components: bounded parse/write plus a
//! reconciliation planner against classic `ATTENDEE` lines.
//!
//! Honest scope: library/planner surface only. Participants are
//! modelled, written back with escaping/folding, and matched to
//! attendees by calendar address / e-mail so a GUI can show one
//! roster instead of duplicates. Nothing here sends invitations,
//! loads images, or proves CalDAV server support for RFC 9073;
//! unknown participant types and properties are preserved, not
//! dropped or invented.

use std::collections::BTreeSet;
use std::fmt;

pub const MAX_PARTICIPANT_BYTES: usize = 1024 * 1024;
pub const MAX_PARTICIPANTS_PER_EVENT: usize = 512;
pub const MAX_PARTICIPANT_FIELD_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParticipantError {
    TooLarge,
    TooMany,
    FieldTooLarge,
    ControlCharacter,
    MissingUid,
    UnterminatedComponent,
}

impl fmt::Display for ParticipantError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParticipantError::TooLarge => {
                write!(f, "participant input exceeds {MAX_PARTICIPANT_BYTES} bytes")
            }
            ParticipantError::TooMany => {
                write!(f, "more than {MAX_PARTICIPANTS_PER_EVENT} participants")
            }
            ParticipantError::FieldTooLarge => {
                write!(
                    f,
                    "participant field exceeds {MAX_PARTICIPANT_FIELD_BYTES} bytes"
                )
            }
            ParticipantError::ControlCharacter => {
                write!(f, "participant input contains control characters")
            }
            ParticipantError::MissingUid => write!(f, "PARTICIPANT component missing UID"),
            ParticipantError::UnterminatedComponent => {
                write!(f, "PARTICIPANT component not terminated")
            }
        }
    }
}
impl std::error::Error for ParticipantError {}
pub type ParticipantResult<T> = Result<T, ParticipantError>;

/// RFC 9073 PARTICIPANT-TYPE values we recognise; anything else is
/// preserved verbatim as `Other` (registries grow; dropping a type
/// would lose information on round-trip).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParticipantType {
    Active,
    Passive,
    Sponsor,
    Contact,
    BookingContact,
    EmergencyContact,
    PublicityContact,
    PlannerContact,
    Performer,
    Speaker,
    Other(String),
}

impl ParticipantType {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "ACTIVE" => Self::Active,
            "PASSIVE" => Self::Passive,
            "SPONSOR" => Self::Sponsor,
            "CONTACT" => Self::Contact,
            "BOOKING-CONTACT" => Self::BookingContact,
            "EMERGENCY-CONTACT" => Self::EmergencyContact,
            "PUBLICITY-CONTACT" => Self::PublicityContact,
            "PLANNER-CONTACT" => Self::PlannerContact,
            "PERFORMER" => Self::Performer,
            "SPEAKER" => Self::Speaker,
            other => Self::Other(other.to_string()),
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            Self::Active => "ACTIVE",
            Self::Passive => "PASSIVE",
            Self::Sponsor => "SPONSOR",
            Self::Contact => "CONTACT",
            Self::BookingContact => "BOOKING-CONTACT",
            Self::EmergencyContact => "EMERGENCY-CONTACT",
            Self::PublicityContact => "PUBLICITY-CONTACT",
            Self::PlannerContact => "PLANNER-CONTACT",
            Self::Performer => "PERFORMER",
            Self::Speaker => "SPEAKER",
            Self::Other(s) => s,
        }
    }
    /// Contacts/sponsors are listed for information; they are not
    /// expected to RSVP like active attendees.
    pub fn expects_rsvp(&self) -> bool {
        matches!(self, Self::Active | Self::Performer | Self::Speaker)
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Active => "participant",
            Self::Passive => "passive participant",
            Self::Sponsor => "sponsor",
            Self::Contact => "contact",
            Self::BookingContact => "booking contact",
            Self::EmergencyContact => "emergency contact",
            Self::PublicityContact => "publicity contact",
            Self::PlannerContact => "planner contact",
            Self::Performer => "performer",
            Self::Speaker => "speaker",
            Self::Other(_) => "participant",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Participant {
    pub uid: String,
    pub participant_type: Option<ParticipantType>,
    pub calendar_address: Option<String>,
    pub email: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub summary: Option<String>,
    pub location: Option<String>,
    pub geo: Option<String>,
    pub color: Option<String>,
    pub image: Option<String>,
    pub contact: Option<String>,
    pub url: Option<String>,
    pub status: Option<String>,
    pub created: Option<String>,
    pub dtstamp: Option<String>,
    pub last_modified: Option<String>,
    pub sequence: Option<u32>,
    /// Unknown `NAME:value` lines, preserved for round-trip.
    pub extra: Vec<String>,
}

impl Participant {
    /// Display label that never leaks a raw calendar-address URI:
    /// name first, then the address part of the e-mail, then type.
    pub fn display_label(&self) -> String {
        if let Some(name) = self.name.as_deref().filter(|n| !n.trim().is_empty()) {
            return name.trim().to_string();
        }
        if let Some(email) = self.email.as_deref().filter(|e| !e.trim().is_empty()) {
            return email.trim().to_string();
        }
        match &self.participant_type {
            Some(t) => t.label().to_string(),
            None => "participant".to_string(),
        }
    }

    /// Normalised match keys (calendar address and e-mail, with
    /// `mailto:` stripped, lowercased) for attendee reconciliation.
    pub fn match_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        for raw in [&self.calendar_address, &self.email] {
            if let Some(v) = raw {
                let k = normalize_address(v);
                if !k.is_empty() && !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        keys
    }

    pub fn expects_rsvp(&self) -> bool {
        self.participant_type
            .as_ref()
            .map(|t| t.expects_rsvp())
            .unwrap_or(true)
    }
}

pub fn normalize_address(raw: &str) -> String {
    let v = raw.trim().trim_matches('"');
    let v = v
        .strip_prefix("mailto:")
        .or_else(|| v.strip_prefix("MAILTO:"))
        .unwrap_or(v);
    v.trim().to_ascii_lowercase()
}

fn unescape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn escape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            other => out.push(other),
        }
    }
    out
}

/// Fold a content line at 75 octets without splitting a UTF-8
/// character (continuation lines start with one space).
fn fold_line(line: &str) -> String {
    if line.len() <= 75 {
        return line.to_string();
    }
    let mut out = String::new();
    let mut col = 0usize;
    for c in line.chars() {
        let w = c.len_utf8();
        if col + w > 75 {
            out.push_str("\r\n ");
            col = 1;
        }
        out.push(c);
        col += w;
    }
    out
}

/// Unfold ICS text into logical lines.
fn unfold(raw: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in raw.replace("\r\n", "\n").split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if (line.starts_with(' ') || line.starts_with('\t')) && !lines.is_empty() {
            let last = lines.last_mut().unwrap();
            last.push_str(&line[1..]);
        } else if !line.is_empty() {
            lines.push(line.to_string());
        }
    }
    lines
}

/// Parse every `BEGIN:PARTICIPANT` … `END:PARTICIPANT` component in
/// an ICS document (or fragment). Components without a UID are an
/// error: RFC 9073 requires one, and inventing one would break
/// cross-references from `PARTICIPANT` property values elsewhere.
pub fn parse_participants(raw: &str) -> ParticipantResult<Vec<Participant>> {
    if raw.len() > MAX_PARTICIPANT_BYTES {
        return Err(ParticipantError::TooLarge);
    }
    if raw
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(ParticipantError::ControlCharacter);
    }
    let mut out: Vec<Participant> = Vec::new();
    let mut current: Option<Participant> = None;
    for line in unfold(raw) {
        let upper = line.to_ascii_uppercase();
        if upper == "BEGIN:PARTICIPANT" {
            if current.is_some() {
                return Err(ParticipantError::UnterminatedComponent);
            }
            if out.len() >= MAX_PARTICIPANTS_PER_EVENT {
                return Err(ParticipantError::TooMany);
            }
            current = Some(Participant::default());
            continue;
        }
        if upper == "END:PARTICIPANT" {
            let p = current
                .take()
                .ok_or(ParticipantError::UnterminatedComponent)?;
            if p.uid.trim().is_empty() {
                return Err(ParticipantError::MissingUid);
            }
            out.push(p);
            continue;
        }
        let Some(p) = current.as_mut() else { continue };
        // Split NAME;PARAMS:value — params are not modelled here,
        // except that the raw line is preserved for unknown names.
        let Some((name_params, value)) = line.split_once(':') else {
            continue;
        };
        if value.len() > MAX_PARTICIPANT_FIELD_BYTES {
            return Err(ParticipantError::FieldTooLarge);
        }
        let name = name_params
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        let text = unescape_text(value.trim());
        match name.as_str() {
            "UID" => p.uid = text,
            "PARTICIPANT-TYPE" => p.participant_type = Some(ParticipantType::parse(&text)),
            "CALENDAR-ADDRESS" => p.calendar_address = Some(text),
            "EMAIL" => p.email = Some(text),
            "NAME" => p.name = Some(text),
            "DESCRIPTION" => p.description = Some(text),
            "SUMMARY" => p.summary = Some(text),
            "LOCATION" => p.location = Some(text),
            "GEO" => p.geo = Some(text),
            "COLOR" => p.color = Some(text),
            "IMAGE" => p.image = Some(text),
            "CONTACT" => p.contact = Some(text),
            "URL" => p.url = Some(text),
            "STATUS" => p.status = Some(text),
            "CREATED" => p.created = Some(text),
            "DTSTAMP" => p.dtstamp = Some(text),
            "LAST-MODIFIED" => p.last_modified = Some(text),
            "SEQUENCE" => p.sequence = text.trim().parse::<u32>().ok(),
            _ => {
                if p.extra.len() < 64 {
                    p.extra.push(line.clone());
                }
            }
        }
    }
    if current.is_some() {
        return Err(ParticipantError::UnterminatedComponent);
    }
    Ok(out)
}

/// Write one participant component with CRLF line endings, escaped
/// text values, and 75-octet folding.
pub fn write_participant(p: &Participant) -> ParticipantResult<String> {
    if p.uid.trim().is_empty() {
        return Err(ParticipantError::MissingUid);
    }
    let mut lines: Vec<String> = vec!["BEGIN:PARTICIPANT".to_string()];
    fn push(lines: &mut Vec<String>, name: &str, value: &str) {
        lines.push(format!("{name}:{}", escape_text(value)));
    }
    push(&mut lines, "UID", &p.uid);
    if let Some(t) = &p.participant_type {
        lines.push(format!("PARTICIPANT-TYPE:{}", t.as_str()));
    }
    if let Some(v) = &p.calendar_address {
        push(&mut lines, "CALENDAR-ADDRESS", v);
    }
    if let Some(v) = &p.email {
        push(&mut lines, "EMAIL", v);
    }
    if let Some(v) = &p.name {
        push(&mut lines, "NAME", v);
    }
    if let Some(v) = &p.summary {
        push(&mut lines, "SUMMARY", v);
    }
    if let Some(v) = &p.description {
        push(&mut lines, "DESCRIPTION", v);
    }
    if let Some(v) = &p.location {
        push(&mut lines, "LOCATION", v);
    }
    if let Some(v) = &p.geo {
        push(&mut lines, "GEO", v);
    }
    if let Some(v) = &p.color {
        push(&mut lines, "COLOR", v);
    }
    if let Some(v) = &p.image {
        push(&mut lines, "IMAGE", v);
    }
    if let Some(v) = &p.contact {
        push(&mut lines, "CONTACT", v);
    }
    if let Some(v) = &p.url {
        push(&mut lines, "URL", v);
    }
    if let Some(v) = &p.status {
        push(&mut lines, "STATUS", v);
    }
    if let Some(v) = &p.created {
        push(&mut lines, "CREATED", v);
    }
    if let Some(v) = &p.dtstamp {
        push(&mut lines, "DTSTAMP", v);
    }
    if let Some(v) = &p.last_modified {
        push(&mut lines, "LAST-MODIFIED", v);
    }
    if let Some(seq) = p.sequence {
        lines.push(format!("SEQUENCE:{seq}"));
    }
    for extra in &p.extra {
        lines.push(extra.clone());
    }
    lines.push("END:PARTICIPANT".to_string());
    let mut out = String::new();
    for line in &lines {
        out.push_str(&fold_line(line));
        out.push_str("\r\n");
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RosterEntryKind {
    /// Participant matched an ATTENDEE line: show once, merged.
    MatchedAttendee,
    /// Participant with no ATTENDEE line (contact/sponsor/etc.).
    ParticipantOnly,
    /// ATTENDEE line with no PARTICIPANT component.
    AttendeeOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterEntry {
    pub label: String,
    pub kind: RosterEntryKind,
    pub participant_uid: Option<String>,
    pub expects_rsvp: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RosterPlan {
    pub entries: Vec<RosterEntry>,
    pub duplicates_removed: usize,
    pub warnings: Vec<String>,
}

/// Reconcile participants with classic attendee addresses into one
/// de-duplicated roster. Duplicate participant UIDs and duplicate
/// match keys are reported, never silently merged into a wrong
/// person: the first occurrence wins and the rest are counted.
pub fn plan_roster(participants: &[Participant], attendee_addresses: &[&str]) -> RosterPlan {
    let mut plan = RosterPlan::default();
    let attendee_keys: BTreeSet<String> = attendee_addresses
        .iter()
        .map(|a| normalize_address(a))
        .filter(|a| !a.is_empty())
        .collect();
    let mut seen_uids: BTreeSet<String> = BTreeSet::new();
    let mut seen_keys: BTreeSet<String> = BTreeSet::new();
    let mut matched_attendees: BTreeSet<String> = BTreeSet::new();
    for p in participants {
        if !seen_uids.insert(p.uid.clone()) {
            plan.duplicates_removed += 1;
            plan.warnings
                .push(format!("duplicate participant UID {}", p.uid));
            continue;
        }
        let keys = p.match_keys();
        if keys.iter().any(|k| seen_keys.contains(k)) {
            plan.duplicates_removed += 1;
            plan.warnings.push(format!(
                "duplicate participant address for {}",
                p.display_label()
            ));
            continue;
        }
        for k in &keys {
            seen_keys.insert(k.clone());
        }
        let matched: Vec<&String> = keys.iter().filter(|k| attendee_keys.contains(*k)).collect();
        for k in &matched {
            matched_attendees.insert((*k).clone());
        }
        let warning = if keys.is_empty() {
            Some("participant has no calendar address or e-mail".to_string())
        } else {
            None
        };
        if let Some(w) = &warning {
            plan.warnings.push(format!("{}: {w}", p.display_label()));
        }
        plan.entries.push(RosterEntry {
            label: p.display_label(),
            kind: if matched.is_empty() {
                RosterEntryKind::ParticipantOnly
            } else {
                RosterEntryKind::MatchedAttendee
            },
            participant_uid: Some(p.uid.clone()),
            expects_rsvp: p.expects_rsvp(),
            warning,
        });
    }
    for addr in attendee_addresses {
        let key = normalize_address(addr);
        if key.is_empty() || matched_attendees.contains(&key) {
            continue;
        }
        if !seen_keys.insert(key.clone()) {
            plan.duplicates_removed += 1;
            continue;
        }
        plan.entries.push(RosterEntry {
            label: key,
            kind: RosterEntryKind::AttendeeOnly,
            participant_uid: None,
            expects_rsvp: true,
            warning: None,
        });
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "BEGIN:VEVENT\r\nUID:event-1\r\nATTENDEE;CN=Ada:mailto:ada@example.com\r\nBEGIN:PARTICIPANT\r\nUID:p-ada\r\nPARTICIPANT-TYPE:ACTIVE\r\nCALENDAR-ADDRESS:mailto:ada@example.com\r\nNAME:Ada Lovelace\r\nEMAIL:ada@example.com\r\nEND:PARTICIPANT\r\nBEGIN:PARTICIPANT\r\nUID:p-venue\r\nPARTICIPANT-TYPE:BOOKING-CONTACT\r\nNAME:Venue Desk\\, Hall B\r\nEMAIL:desk@venue.example\r\nX-CUSTOM-THING:kept\r\nEND:PARTICIPANT\r\nEND:VEVENT\r\n";

    #[test]
    fn parses_participants_inside_event() {
        let ps = parse_participants(SAMPLE).unwrap();
        assert_eq!(ps.len(), 2);
        assert_eq!(ps[0].participant_type, Some(ParticipantType::Active));
        assert_eq!(ps[1].name.as_deref(), Some("Venue Desk, Hall B"));
        assert_eq!(ps[1].extra, vec!["X-CUSTOM-THING:kept".to_string()]);
        assert!(ps[0].expects_rsvp());
        assert!(!ps[1].expects_rsvp());
    }

    #[test]
    fn roster_merges_attendee_and_keeps_contacts() {
        let ps = parse_participants(SAMPLE).unwrap();
        let plan = plan_roster(&ps, &["mailto:ada@example.com", "grace@example.com"]);
        assert_eq!(plan.entries.len(), 3);
        assert_eq!(plan.entries[0].kind, RosterEntryKind::MatchedAttendee);
        assert_eq!(plan.entries[1].kind, RosterEntryKind::ParticipantOnly);
        assert_eq!(plan.entries[2].kind, RosterEntryKind::AttendeeOnly);
        assert_eq!(plan.duplicates_removed, 0);
    }

    #[test]
    fn roster_dedupes_uid_and_address_with_warnings() {
        let ps = parse_participants(SAMPLE).unwrap();
        let mut dup = ps.clone();
        dup.push(ps[0].clone());
        let mut same_addr = ps[0].clone();
        same_addr.uid = "p-other".to_string();
        dup.push(same_addr);
        let plan = plan_roster(&dup, &[]);
        assert_eq!(plan.duplicates_removed, 2);
        assert_eq!(plan.warnings.len(), 2);
        assert_eq!(plan.entries.len(), 2);
    }

    #[test]
    fn write_round_trips_and_folds() {
        let p = Participant {
            uid: "p-1".to_string(),
            participant_type: Some(ParticipantType::Speaker),
            name: Some("A very long speaker name that will definitely exceed seventy-five octets in one line".to_string()),
            email: Some("speaker@example.com".to_string()),
            description: Some("line one\nline; two".to_string()),
            sequence: Some(3),
            ..Default::default()
        };
        let written = write_participant(&p).unwrap();
        assert!(written.contains("\r\n "));
        let back = parse_participants(&written).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, p.name);
        assert_eq!(back[0].description, p.description);
        assert_eq!(back[0].sequence, Some(3));
    }

    #[test]
    fn unknown_type_preserved_and_label_safe() {
        let raw = "BEGIN:PARTICIPANT\nUID:p-x\nPARTICIPANT-TYPE:X-FUTURE-ROLE\nCALENDAR-ADDRESS:https://example.com/cal/secret-token\nEND:PARTICIPANT\n";
        let ps = parse_participants(raw).unwrap();
        assert_eq!(
            ps[0].participant_type,
            Some(ParticipantType::Other("X-FUTURE-ROLE".to_string()))
        );
        // Label must not leak the raw calendar-address URI.
        assert!(!ps[0].display_label().contains("secret-token"));
        let written = write_participant(&ps[0]).unwrap();
        assert!(written.contains("PARTICIPANT-TYPE:X-FUTURE-ROLE"));
    }

    #[test]
    fn missing_uid_and_unterminated_are_errors() {
        assert_eq!(
            parse_participants("BEGIN:PARTICIPANT\nNAME:No Uid\nEND:PARTICIPANT\n"),
            Err(ParticipantError::MissingUid)
        );
        assert_eq!(
            parse_participants("BEGIN:PARTICIPANT\nUID:p-1\n"),
            Err(ParticipantError::UnterminatedComponent)
        );
        assert!(write_participant(&Participant::default()).is_err());
    }

    #[test]
    fn participant_without_address_warns_in_roster() {
        let raw = "BEGIN:PARTICIPANT\nUID:p-anon\nPARTICIPANT-TYPE:SPONSOR\nNAME:Anonymous Sponsor\nEND:PARTICIPANT\n";
        let ps = parse_participants(raw).unwrap();
        let plan = plan_roster(&ps, &[]);
        assert_eq!(plan.entries.len(), 1);
        assert!(plan.entries[0].warning.is_some());
        assert!(!plan.entries[0].expects_rsvp);
    }
}
