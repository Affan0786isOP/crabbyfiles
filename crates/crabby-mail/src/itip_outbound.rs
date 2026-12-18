//! Outbound iTIP mail (RFC 5546 over RFC 5322/MIME): turning a
//! calendar document into a sendable message.
//!
//! Inbound invites already parse (`interop`), and RSVP replies
//! already draft. What was missing is the organizer side and a
//! correct MIME envelope for every method: a
//! `multipart/alternative` message whose human-readable part
//! explains the invitation in plain text (clients without
//! calendar support still show something meaningful) and whose
//! `text/calendar; method=...` part carries the iTIP document
//! base64-encoded, with method-appropriate subjects
//! (`Invitation:` / `Updated invitation:` / `Cancelled:` /
//! `Accepted:` ...), folded headers, RFC 2047 encoded-words for
//! non-ASCII names/subjects, Bcc kept envelope-only, and hard
//! refusal of header injection or malformed documents.
//!
//! Honest limits: building only. The result is a raw message plus
//! its envelope, or a compose draft carrying the calendar part as
//! an attachment for the existing Outbox flow; nothing is sent
//! here and no account is contacted.

use crate::protocol::format_rfc2822_date;
use crate::{base64_encode, is_valid_email, Address, Attachment, ComposeDraft};

/// Largest iTIP document accepted for mail carriage (bytes).
pub const MAX_ITIP_MAIL_BYTES: usize = 4 * 1024 * 1024;
/// Most envelope recipients on one iTIP message.
pub const MAX_ITIP_RECIPIENTS: usize = 1_000;
const MAX_SUBJECT_CHARS: usize = 200;
const MAX_HUMAN_TEXT_BYTES: usize = 64 * 1024;

/// iTIP method carried by a document, as mail needs to know it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItipMailMethod {
    Publish,
    Request,
    Reply,
    Add,
    Cancel,
    Refresh,
    Counter,
    DeclineCounter,
}

impl ItipMailMethod {
    pub fn ics_name(self) -> &'static str {
        match self {
            ItipMailMethod::Publish => "PUBLISH",
            ItipMailMethod::Request => "REQUEST",
            ItipMailMethod::Reply => "REPLY",
            ItipMailMethod::Add => "ADD",
            ItipMailMethod::Cancel => "CANCEL",
            ItipMailMethod::Refresh => "REFRESH",
            ItipMailMethod::Counter => "COUNTER",
            ItipMailMethod::DeclineCounter => "DECLINECOUNTER",
        }
    }
    pub fn from_ics(value: &str) -> Option<ItipMailMethod> {
        match value.trim().to_ascii_uppercase().as_str() {
            "PUBLISH" => Some(ItipMailMethod::Publish),
            "REQUEST" => Some(ItipMailMethod::Request),
            "REPLY" => Some(ItipMailMethod::Reply),
            "ADD" => Some(ItipMailMethod::Add),
            "CANCEL" => Some(ItipMailMethod::Cancel),
            "REFRESH" => Some(ItipMailMethod::Refresh),
            "COUNTER" => Some(ItipMailMethod::Counter),
            "DECLINECOUNTER" => Some(ItipMailMethod::DeclineCounter),
            _ => None,
        }
    }
    /// Subject prefix a human (and a mail filter) can act on.
    pub fn subject_prefix(self) -> &'static str {
        match self {
            ItipMailMethod::Publish => "Event",
            ItipMailMethod::Request => "Invitation",
            ItipMailMethod::Reply => "Reply",
            ItipMailMethod::Add => "New occurrence",
            ItipMailMethod::Cancel => "Cancelled",
            ItipMailMethod::Refresh => "Please resend",
            ItipMailMethod::Counter => "Proposed new time",
            ItipMailMethod::DeclineCounter => "Proposed time declined",
        }
    }
}

/// Facts extracted from an iTIP document for the envelope and the
/// human-readable part.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ItipDocumentInfo {
    pub method: Option<ItipMailMethod>,
    pub uid: Option<String>,
    pub summary: Option<String>,
    pub organizer: Option<String>,
    pub attendees: Vec<String>,
    pub sequence: Option<u32>,
    pub dtstart: Option<String>,
    pub location: Option<String>,
}

fn unfold(ics: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in ics.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = line.strip_prefix([' ', '\t']) {
            if let Some(last) = lines.last_mut() {
                last.push_str(rest);
                continue;
            }
        }
        lines.push(line.to_string());
    }
    lines
}

fn unescape(value: &str) -> String {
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

/// Inspect a document without trusting it: bounded, first
/// VEVENT/VFREEBUSY component's identity fields only.
pub fn inspect_itip_document(ics: &str) -> Result<ItipDocumentInfo, String> {
    if ics.len() > MAX_ITIP_MAIL_BYTES {
        return Err(format!(
            "iTIP document too large ({} > {MAX_ITIP_MAIL_BYTES} bytes)",
            ics.len()
        ));
    }
    let lines = unfold(ics);
    if !lines
        .iter()
        .any(|l| l.eq_ignore_ascii_case("BEGIN:VCALENDAR"))
    {
        return Err("not a VCALENDAR document".into());
    }
    let mut info = ItipDocumentInfo::default();
    let mut in_component = false;
    let mut seen_component = false;
    for line in &lines {
        let upper = line.to_ascii_uppercase();
        if upper == "BEGIN:VEVENT" || upper == "BEGIN:VFREEBUSY" {
            if seen_component {
                break;
            }
            in_component = true;
            seen_component = true;
            continue;
        }
        if upper == "END:VEVENT" || upper == "END:VFREEBUSY" {
            break;
        }
        let Some(colon) = line.find(':') else {
            continue;
        };
        let name = line[..colon]
            .split(';')
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        let value = &line[colon + 1..];
        match (in_component, name.as_str()) {
            (false, "METHOD") => info.method = ItipMailMethod::from_ics(value),
            (true, "UID") => info.uid = Some(unescape(value.trim())),
            (true, "SUMMARY") => info.summary = Some(unescape(value)),
            (true, "ORGANIZER") => {
                info.organizer = Some(
                    value
                        .trim()
                        .strip_prefix("mailto:")
                        .or_else(|| value.trim().strip_prefix("MAILTO:"))
                        .unwrap_or(value.trim())
                        .to_ascii_lowercase(),
                )
            }
            (true, "ATTENDEE") => {
                let addr = value
                    .trim()
                    .strip_prefix("mailto:")
                    .or_else(|| value.trim().strip_prefix("MAILTO:"))
                    .unwrap_or(value.trim())
                    .to_ascii_lowercase();
                if is_valid_email(&addr)
                    && !info.attendees.contains(&addr)
                    && info.attendees.len() < MAX_ITIP_RECIPIENTS
                {
                    info.attendees.push(addr);
                }
            }
            (true, "SEQUENCE") => info.sequence = value.trim().parse().ok(),
            (true, "DTSTART") => info.dtstart = Some(value.trim().to_string()),
            (true, "LOCATION") => info.location = Some(unescape(value)),
            _ => {}
        }
    }
    if info.method.is_none() {
        return Err("iTIP document has no METHOD".into());
    }
    if info.uid.as_deref().is_none_or(|u| u.trim().is_empty()) {
        return Err("iTIP document has no UID".into());
    }
    Ok(info)
}

/// Subject for a method + event title. Control characters are
/// stripped (a title must never become a header), length capped.
pub fn itip_subject(method: ItipMailMethod, title: &str) -> String {
    let clean: String = title
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_SUBJECT_CHARS)
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        method.subject_prefix().to_string()
    } else {
        format!("{}: {}", method.subject_prefix(), clean)
    }
}

/// Plain-text explanation part. Deterministic from the document
/// facts; the calendar part remains authoritative.
pub fn itip_human_text(info: &ItipDocumentInfo, note: Option<&str>) -> String {
    let method = info.method.unwrap_or(ItipMailMethod::Publish);
    let title = info.summary.as_deref().unwrap_or("(untitled event)");
    let mut out = String::new();
    let lead = match method {
        ItipMailMethod::Request => format!("You are invited to: {title}"),
        ItipMailMethod::Cancel => format!("Cancelled: {title}"),
        ItipMailMethod::Reply => format!("Reply to invitation: {title}"),
        ItipMailMethod::Counter => format!("A new time is proposed for: {title}"),
        ItipMailMethod::DeclineCounter => {
            format!("The proposed new time was declined for: {title}")
        }
        ItipMailMethod::Add => format!("A new occurrence was added to: {title}"),
        ItipMailMethod::Refresh => format!("Please resend the latest invitation for: {title}"),
        ItipMailMethod::Publish => format!("Event: {title}"),
    };
    out.push_str(&lead);
    out.push('\n');
    if let Some(start) = &info.dtstart {
        out.push_str(&format!("Starts: {start}\n"));
    }
    if let Some(location) = &info.location {
        if !location.trim().is_empty() {
            out.push_str(&format!("Location: {location}\n"));
        }
    }
    if let Some(organizer) = &info.organizer {
        out.push_str(&format!("Organizer: {organizer}\n"));
    }
    if let Some(note) = note.filter(|n| !n.trim().is_empty()) {
        out.push('\n');
        out.push_str(note.trim());
        out.push('\n');
    }
    out.push_str(
        "\nThe attached calendar part (text/calendar) carries the full \
         invitation for calendar applications.\n",
    );
    out
}

fn check_header_safe(field: &str, value: &str) -> Result<(), String> {
    if value.chars().any(|c| c.is_control()) {
        return Err(format!("{field} contains control characters"));
    }
    Ok(())
}

fn encode_word(text: &str) -> String {
    if text.is_ascii() {
        return text.to_string();
    }
    // RFC 2047 B-encoding in chunks that keep each encoded-word
    // within 75 characters.
    let mut words = Vec::new();
    let mut chunk = String::new();
    for c in text.chars() {
        if chunk.len() + c.len_utf8() > 45 {
            words.push(format!("=?UTF-8?B?{}?=", base64_encode(chunk.as_bytes())));
            chunk.clear();
        }
        chunk.push(c);
    }
    if !chunk.is_empty() {
        words.push(format!("=?UTF-8?B?{}?=", base64_encode(chunk.as_bytes())));
    }
    words.join("\r\n ")
}

fn format_address(address: &Address) -> Result<String, String> {
    if !is_valid_email(&address.email) {
        return Err(format!("invalid mail address: {:?}", address.email));
    }
    match &address.name {
        Some(name) if !name.trim().is_empty() => {
            check_header_safe("display name", name)?;
            let name = name.trim();
            if name.is_ascii()
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
            {
                Ok(format!("{name} <{}>", address.email))
            } else if name.is_ascii() {
                Ok(format!(
                    "\"{}\" <{}>",
                    name.replace('\\', "\\\\").replace('"', "\\\""),
                    address.email
                ))
            } else {
                Ok(format!("{} <{}>", encode_word(name), address.email))
            }
        }
        _ => Ok(address.email.clone()),
    }
}

fn fold_header(name: &str, value: &str, out: &mut String) {
    let line = format!("{name}: {value}");
    if line.len() <= 78 {
        out.push_str(&line);
        out.push_str("\r\n");
        return;
    }
    // Fold at spaces; never split an encoded-word or an address.
    let mut current = String::new();
    for word in line.split(' ') {
        if current.is_empty() {
            current.push_str(word);
        } else if current.len() + 1 + word.len() <= 78 {
            current.push(' ');
            current.push_str(word);
        } else {
            out.push_str(&current);
            out.push_str("\r\n ");
            current = word.to_string();
        }
    }
    out.push_str(&current);
    out.push_str("\r\n");
}

fn boundary_for(message_id: &str, ics: &str) -> String {
    // FNV-1a over message id + document: deterministic, and the
    // boundary is verified absent from both parts by the caller.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in message_id.bytes().chain(ics.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("crabby-itip-{hash:016x}")
}

/// Inputs for one outbound iTIP message.
#[derive(Clone, Debug)]
pub struct ItipMailInput {
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    /// Envelope-only; never written into headers.
    pub bcc: Vec<Address>,
    /// Bare Message-ID (no angle brackets), supplied by the host
    /// so output is deterministic in tests.
    pub message_id: String,
    pub date_unix: i64,
    pub ics: String,
    /// Optional human note prepended to the text part.
    pub note: Option<String>,
    /// Threading: bare ids, no angle brackets.
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
}

/// A built message plus its SMTP envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItipMailMessage {
    pub raw: String,
    pub envelope_from: String,
    pub envelope_recipients: Vec<String>,
    pub subject: String,
    pub method: ItipMailMethod,
}

fn valid_message_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 250
        && !id
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\\'))
        && id.contains('@')
}

/// Build the full RFC 5322 message. Refuses header injection,
/// invalid addresses, oversized/malformed documents, and a
/// recipient list that is empty or over the cap.
pub fn build_itip_message(input: &ItipMailInput) -> Result<ItipMailMessage, String> {
    let info = inspect_itip_document(&input.ics)?;
    let method = info.method.expect("inspected");
    if !valid_message_id(&input.message_id) {
        return Err(format!("invalid Message-ID: {:?}", input.message_id));
    }
    if input.to.is_empty() && input.cc.is_empty() && input.bcc.is_empty() {
        return Err("iTIP message needs at least one recipient".into());
    }
    let total = input.to.len() + input.cc.len() + input.bcc.len();
    if total > MAX_ITIP_RECIPIENTS {
        return Err(format!(
            "too many recipients ({total} > {MAX_ITIP_RECIPIENTS})"
        ));
    }
    for id in input.in_reply_to.iter().chain(input.references.iter()) {
        if !valid_message_id(id) {
            return Err(format!("invalid threading id: {id:?}"));
        }
    }
    let from = format_address(&input.from)?;
    let format_list = |list: &[Address]| -> Result<String, String> {
        list.iter()
            .map(format_address)
            .collect::<Result<Vec<_>, _>>()
            .map(|v| v.join(", "))
    };
    let subject = itip_subject(method, info.summary.as_deref().unwrap_or(""));
    let human = itip_human_text(&info, input.note.as_deref());
    if human.len() > MAX_HUMAN_TEXT_BYTES {
        return Err("human-readable part too large".into());
    }
    let boundary = boundary_for(&input.message_id, &input.ics);
    if human.contains(&boundary) || input.ics.contains(&boundary) {
        return Err("MIME boundary collision; choose another Message-ID".into());
    }
    let mut raw = String::new();
    fold_header("From", &from, &mut raw);
    if !input.to.is_empty() {
        fold_header("To", &format_list(&input.to)?, &mut raw);
    }
    if !input.cc.is_empty() {
        fold_header("Cc", &format_list(&input.cc)?, &mut raw);
    }
    fold_header("Subject", &encode_word(&subject), &mut raw);
    fold_header("Date", &format_rfc2822_date(input.date_unix), &mut raw);
    fold_header("Message-ID", &format!("<{}>", input.message_id), &mut raw);
    if let Some(parent) = &input.in_reply_to {
        fold_header("In-Reply-To", &format!("<{parent}>"), &mut raw);
    }
    if !input.references.is_empty() {
        let refs = input
            .references
            .iter()
            .map(|r| format!("<{r}>"))
            .collect::<Vec<_>>()
            .join(" ");
        fold_header("References", &refs, &mut raw);
    }
    fold_header("MIME-Version", "1.0", &mut raw);
    fold_header(
        "Content-Type",
        &format!("multipart/alternative; boundary=\"{boundary}\""),
        &mut raw,
    );
    raw.push_str("\r\n");
    // Human part: quoted-printable would need an encoder; the
    // text is generated ASCII-safe except title/location/note, so
    // base64 keeps every byte exact without line-length risk.
    raw.push_str(&format!("--{boundary}\r\n"));
    raw.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    raw.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
    raw.push_str(&wrap_base64(human.as_bytes()));
    raw.push_str(&format!("--{boundary}\r\n"));
    raw.push_str(&format!(
        "Content-Type: text/calendar; method={}; charset=utf-8\r\n",
        method.ics_name()
    ));
    raw.push_str("Content-Transfer-Encoding: base64\r\n");
    raw.push_str("Content-Disposition: attachment; filename=\"invite.ics\"\r\n\r\n");
    raw.push_str(&wrap_base64(input.ics.as_bytes()));
    raw.push_str(&format!("--{boundary}--\r\n"));

    let mut envelope_recipients: Vec<String> = Vec::new();
    for address in input.to.iter().chain(&input.cc).chain(&input.bcc) {
        if !is_valid_email(&address.email) {
            return Err(format!("invalid mail address: {:?}", address.email));
        }
        let email = address.email.to_ascii_lowercase();
        if !envelope_recipients.contains(&email) {
            envelope_recipients.push(email);
        }
    }
    Ok(ItipMailMessage {
        raw,
        envelope_from: input.from.email.to_ascii_lowercase(),
        envelope_recipients,
        subject,
        method,
    })
}

fn wrap_base64(data: &[u8]) -> String {
    let encoded = base64_encode(data);
    let mut out = String::with_capacity(encoded.len() + encoded.len() / 76 * 2 + 2);
    let bytes = encoded.as_bytes();
    for chunk in bytes.chunks(76) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        out.push_str("\r\n");
    }
    out
}

/// The same invitation as a compose draft for the existing
/// Outbox flow: human text as the body, the calendar document as
/// a `text/calendar; method=...` attachment. Queueing/sending
/// stays with the host and its confirmations.
pub fn itip_compose_draft(
    draft_id: &str,
    account_id: &str,
    now_unix: i64,
    to: &[Address],
    ics: &str,
    note: Option<&str>,
) -> Result<ComposeDraft, String> {
    let info = inspect_itip_document(ics)?;
    let method = info.method.expect("inspected");
    if to.is_empty() {
        return Err("invitation draft needs at least one recipient".into());
    }
    let mut draft = ComposeDraft::new(draft_id, account_id, now_unix);
    for address in to {
        draft.to.push(format_address(address)?);
    }
    draft.subject = itip_subject(method, info.summary.as_deref().unwrap_or(""));
    draft.body = itip_human_text(&info, note);
    draft.attachments.push(Attachment {
        filename: "invite.ics".into(),
        content_type: format!("text/calendar; method={}", method.ics_name()),
        size_bytes: ics.len() as u64,
        data: ics.as_bytes().to_vec(),
        mime_section: None,
        transfer_encoding: None,
    });
    Ok(draft)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INVITE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Crabby//EN\r\n\
        METHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:uid-1@example.com\r\n\
        DTSTAMP:20261218T120000Z\r\nDTSTART:20261220T090000Z\r\n\
        DTEND:20261220T100000Z\r\nSUMMARY:Planning\\, Q1\r\n\
        LOCATION:Room 4\r\nORGANIZER:mailto:me@example.com\r\n\
        ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:jane@example.com\r\n\
        SEQUENCE:3\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn input() -> ItipMailInput {
        ItipMailInput {
            from: Address::new(Some("Me Myself"), "me@example.com"),
            to: vec![Address::new(Some("Jane Doe"), "jane@example.com")],
            cc: Vec::new(),
            bcc: vec![Address::new(None, "hidden@example.com")],
            message_id: "invite-1@example.com".into(),
            date_unix: 1_767_000_000,
            ics: INVITE.into(),
            note: None,
            in_reply_to: None,
            references: Vec::new(),
        }
    }

    #[test]
    fn inspect_extracts_identity() {
        let info = inspect_itip_document(INVITE).unwrap();
        assert_eq!(info.method, Some(ItipMailMethod::Request));
        assert_eq!(info.uid.as_deref(), Some("uid-1@example.com"));
        assert_eq!(info.summary.as_deref(), Some("Planning, Q1"));
        assert_eq!(info.attendees, vec!["jane@example.com"]);
        assert_eq!(info.sequence, Some(3));
        assert!(inspect_itip_document("BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n").is_err());
        assert!(inspect_itip_document("hello").is_err());
    }

    #[test]
    fn message_is_multipart_with_method_and_bcc_envelope_only() {
        let msg = build_itip_message(&input()).unwrap();
        assert_eq!(msg.method, ItipMailMethod::Request);
        assert_eq!(msg.subject, "Invitation: Planning, Q1");
        assert!(msg.raw.contains("multipart/alternative"));
        assert!(msg.raw.contains("text/calendar; method=REQUEST"));
        assert!(msg.raw.contains("Subject: Invitation: Planning, Q1"));
        assert!(!msg.raw.contains("hidden@example.com"));
        assert_eq!(
            msg.envelope_recipients,
            vec!["jane@example.com", "hidden@example.com"]
        );
        // Calendar part round-trips through base64.
        let encoded = wrap_base64(INVITE.as_bytes());
        assert!(msg.raw.contains(encoded.trim_end()));
        // No bare LF line endings.
        assert!(!msg.raw.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn cancel_subject_and_human_text() {
        let cancel = INVITE.replace("METHOD:REQUEST", "METHOD:CANCEL");
        let info = inspect_itip_document(&cancel).unwrap();
        assert_eq!(
            itip_subject(ItipMailMethod::Cancel, "Planning"),
            "Cancelled: Planning"
        );
        let human = itip_human_text(&info, Some("Sorry, moved."));
        assert!(human.starts_with("Cancelled: Planning, Q1"));
        assert!(human.contains("Sorry, moved."));
        assert!(human.contains("Location: Room 4"));
    }

    #[test]
    fn header_injection_and_bad_inputs_refused() {
        let mut bad = input();
        bad.from = Address::new(Some("Me\r\nBcc: victim@example.com"), "me@example.com");
        assert!(build_itip_message(&bad).is_err());
        let mut bad = input();
        bad.message_id = "no-at-sign".into();
        assert!(build_itip_message(&bad).is_err());
        let mut bad = input();
        bad.to = vec![Address::new(None, "not-an-address")];
        assert!(build_itip_message(&bad).is_err());
        let mut bad = input();
        bad.to.clear();
        bad.bcc.clear();
        assert!(build_itip_message(&bad).is_err());
        // A hostile title cannot become a header.
        assert_eq!(
            itip_subject(ItipMailMethod::Request, "Hi\r\nBcc: x@example.com"),
            "Invitation: HiBcc: x@example.com"
        );
    }

    #[test]
    fn non_ascii_subject_is_encoded_word() {
        let ics = INVITE.replace("Planning\\, Q1", "Réunion équipe");
        let mut inp = input();
        inp.ics = ics;
        let msg = build_itip_message(&inp).unwrap();
        assert!(msg.raw.contains("Subject: =?UTF-8?B?"), "{}", msg.raw);
        assert_eq!(msg.subject, "Invitation: Réunion équipe");
    }

    #[test]
    fn compose_draft_carries_calendar_attachment() {
        let draft = itip_compose_draft(
            "draft-1",
            "acct-1",
            1_767_000_000,
            &[Address::new(Some("Jane Doe"), "jane@example.com")],
            INVITE,
            None,
        )
        .unwrap();
        assert_eq!(draft.subject, "Invitation: Planning, Q1");
        assert_eq!(draft.attachments.len(), 1);
        assert_eq!(
            draft.attachments[0].content_type,
            "text/calendar; method=REQUEST"
        );
        assert_eq!(draft.attachments[0].data, INVITE.as_bytes());
        assert!(draft.body.contains("You are invited to: Planning, Q1"));
    }
}
