//! Truncation/mutation no-panic coverage for the ICS parser (issue #10).
//!
//! `.ics` files are untrusted input (mail attachments, CalDAV bodies,
//! downloads). Every truncation prefix of a valid document and systematic
//! single-character mutations of it must return Ok or an honest Err from
//! `parse_ics`, never panic. Bounded: the seed is under 2 KiB, so the
//! loops below are a few thousand small parses.

use crabby_calendar::ics::parse_ics;

const SEED: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//Example//EN\r\n\
X-WR-CALNAME:Work\\, Main\r\n\
BEGIN:VTIMEZONE\r\n\
TZID:Custom/Zone\r\n\
BEGIN:STANDARD\r\n\
DTSTART:19701101T020000\r\n\
RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\r\n\
TZOFFSETFROM:-0400\r\n\
TZOFFSETTO:-0500\r\n\
TZNAME:EST\r\n\
END:STANDARD\r\n\
BEGIN:DAYLIGHT\r\n\
DTSTART:19700308T020000\r\n\
RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\r\n\
TZOFFSETFROM:-0500\r\n\
TZOFFSETTO:-0400\r\n\
TZNAME:EDT\r\n\
END:DAYLIGHT\r\n\
END:VTIMEZONE\r\n\
BEGIN:VEVENT\r\n\
UID:standup-1@example.com\r\n\
DTSTAMP:20261201T120000Z\r\n\
DTSTART;TZID=Custom/Zone:20261214T093000\r\n\
DTEND;TZID=Custom/Zone:20261214T094500\r\n\
SUMMARY:Team standup\\; daily sync ü\r\n\
DESCRIPTION:Notes\\nBring updates\r\n\
LOCATION:Room 4\\, Building B\r\n\
RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR;UNTIL=20261225T235959\r\n\
EXDATE;TZID=Custom/Zone:20261223T093000\r\n\
BEGIN:VALARM\r\n\
ACTION:DISPLAY\r\n\
TRIGGER:-PT10M\r\n\
REPEAT:2\r\n\
DURATION:PT5M\r\n\
END:VALARM\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:holiday-1@example.com\r\n\
DTSTART;VALUE=DATE:20261225\r\n\
DTEND;VALUE=DATE:20261226\r\n\
SUMMARY:Christmas Day\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

fn exercise(input: &str) {
    let _ = parse_ics(input, "work", "Fallback", "#1E3A5F");
}

#[test]
fn ics_seed_is_valid() {
    let import = parse_ics(SEED, "work", "Fallback", "#1E3A5F").expect("seed ICS must parse");
    assert_eq!(import.events.len(), 2);
}

#[test]
fn ics_every_truncation_never_panics() {
    for cut in 0..SEED.len() {
        if SEED.is_char_boundary(cut) {
            exercise(&SEED[..cut]);
        }
    }
    // Trailing garbage and a second concatenated document too.
    exercise(&format!("{SEED}GARBAGE WITHOUT COLONS\r\n"));
    exercise(&format!("{SEED}{SEED}"));
}

#[test]
fn ics_single_char_mutations_never_panic() {
    // Structurally interesting replacements: property/parameter
    // separators, line breaks, digits, and the UTC designator.
    for (index, original) in SEED.char_indices() {
        for replacement in [':', ';', '=', '\n', '9', 'Z'] {
            if replacement == original {
                continue;
            }
            let mut mutated = String::with_capacity(SEED.len());
            mutated.push_str(&SEED[..index]);
            mutated.push(replacement);
            mutated.push_str(&SEED[index + original.len_utf8()..]);
            exercise(&mutated);
        }
    }
}
