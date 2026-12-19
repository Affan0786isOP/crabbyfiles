//! Deterministic mutation-fuzz regression for every public parser
//! that consumes untrusted input (server replies, message bodies,
//! attachments, imported files). Seeds are small valid documents;
//! a fixed-seed xorshift PRNG applies truncations, byte flips,
//! insertions of structurally interesting tokens, and chunk
//! duplication/deletion. Every parser must return Ok/Err/Option --
//! never panic, hang, or allocate without bound. This is offline
//! evidence only; it does not claim real-server interop.

use crabby_mail::arc::{parse_arc_header_block, parse_arc_headers};
use crabby_mail::authentication::{
    parse_authentication_results, parse_dkim_signature_domain, parse_received_spf,
};
use crabby_mail::carddav::{parse_card_listing, parse_discovery};
use crabby_mail::contacts::{parse_contacts_csv, parse_vcards};
use crabby_mail::dsn::{parse_delivery_status, parse_disposition_notification};
use crabby_mail::interop::{parse_calendar_invite, parse_ics_datetime, parse_mbox};
use crabby_mail::itip_queue::parse_itip_handoff;
use crabby_mail::jmap::{
    parse_changes, parse_identity, parse_mailbox, parse_response, parse_search_snippet,
    parse_session, parse_set_result, parse_state_change, parse_thread,
};
use crabby_mail::oauth::{parse_callback, parse_http_response, parse_https_url};
use crabby_mail::openpgp::{
    decode_maybe_armor, parse_armor, parse_autocrypt_header, parse_keys, parse_packets,
    parse_pgp_mime, ArmorKind,
};
use crabby_mail::outbox_planner::parse_enhanced_status;
use crabby_mail::pgp_surface::{
    parse_key_http_response, parse_key_https_url, parse_keyserver_index, HarvestWatermark,
};
use crabby_mail::protocol::{
    parse_enhanced_code, parse_imap_flags, parse_uid_set, parse_untagged_event,
};
use crabby_mail::quota::{parse_quota_response, parse_quota_responses, parse_quotaroot_response};
use crabby_mail::regex::Regex;
use crabby_mail::safety::{extract_links_html, extract_links_text, parse_mdn_request};
use crabby_mail::search_index::parse_query;
use crabby_mail::sieve::{
    parse_managesieve_capabilities, parse_managesieve_listscripts, parse_managesieve_response,
    parse_sieve,
};
use crabby_mail::trust_reporting::{
    parse_bimi_record, parse_mta_sts_policy, parse_mta_sts_txt, parse_tls_rpt_record,
};
use crabby_mail::{
    decode_charset, decode_header_value, decode_quoted_printable, decode_transfer_bytes,
    html_to_safe_text, parse_address_list, parse_headers, parse_imap_label_identity, parse_json,
    parse_mime_message, parse_rfc2822_date,
};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

const TOKENS: &[&str] = &[
    "\r\n",
    "\n",
    ":",
    ";",
    "=",
    "\"",
    "'",
    "<",
    ">",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    "\\",
    "/",
    "@",
    "999999999999999999999999",
    "-1",
    "0",
    "\u{0}",
    "ü",
    "İ",
    "�",
    "--boundary",
    "BEGIN:",
    "END:",
    "%2e%2e",
    "&#x110000;",
    "&amp;",
    "=?utf-8?B?",
    "?=",
    "18446744073709551615",
    "1:4294967295",
    "\t",
    " ",
    "..",
    "Z",
    "T",
    "*",
    "+",
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
];

fn mutate(rng: &mut Rng, seed: &str) -> String {
    let mut s = seed.to_string();
    for _ in 0..1 + rng.below(4) {
        if s.is_empty() {
            s.push_str(TOKENS[rng.below(TOKENS.len())]);
            continue;
        }
        // Work on char boundaries only; byte parsers get raw flips below.
        let boundaries: Vec<usize> = s.char_indices().map(|(i, _)| i).chain([s.len()]).collect();
        let at = boundaries[rng.below(boundaries.len())];
        match rng.below(5) {
            0 => s.truncate(at),
            1 => s.insert_str(at, TOKENS[rng.below(TOKENS.len())]),
            2 => {
                // Delete a span.
                let end = boundaries[rng.below(boundaries.len())];
                let (lo, hi) = if at <= end { (at, end) } else { (end, at) };
                s.replace_range(lo..hi, "");
            }
            3 => {
                // Duplicate a span elsewhere (amplification attempt).
                let end = boundaries[rng.below(boundaries.len())];
                let (lo, hi) = if at <= end { (at, end) } else { (end, at) };
                let chunk = s[lo..hi].to_string();
                if s.len() + chunk.len() <= 64 * 1024 {
                    let pos = boundaries[rng.below(boundaries.len())];
                    s.insert_str(pos, &chunk);
                }
            }
            _ => {
                // Replace one char with a token.
                if at < s.len() {
                    let ch_len = s[at..].chars().next().map_or(0, |c| c.len_utf8());
                    s.replace_range(at..at + ch_len, TOKENS[rng.below(TOKENS.len())]);
                }
            }
        }
        if s.len() > 64 * 1024 {
            s.truncate(64 * 1024);
            while !s.is_char_boundary(s.len()) {
                s.pop();
            }
        }
    }
    s
}

fn exercise<F: Fn(&str)>(seed: &str, rounds: usize, f: F) {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ seed.len() as u64);
    f(seed);
    for cut in (0..seed.len()).step_by(7) {
        if seed.is_char_boundary(cut) {
            f(&seed[..cut]);
        }
    }
    for _ in 0..rounds {
        f(&mutate(&mut rng, seed));
    }
}

const EML: &str = "From: Alice <alice@example.com>\r\nTo: bob@example.com\r\nSubject: =?utf-8?Q?caf=C3=A9?=\r\nDate: Sat, 19 Dec 2026 01:00:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"bb\"\r\nAuthentication-Results: mx.example; spf=pass smtp.mailfrom=example.com; dkim=pass header.d=example.com\r\nReceived-SPF: pass (mx) client-ip=192.0.2.1\r\nDKIM-Signature: v=1; d=example.com; s=sel; bh=abc=; b=def=\r\nARC-Seal: i=1; a=rsa-sha256; d=example.com; s=sel; cv=none; b=xyz=\r\nARC-Message-Signature: i=1; a=rsa-sha256; d=example.com; s=sel; bh=abc=; b=def=\r\nARC-Authentication-Results: i=1; mx.example; spf=pass\r\nAutocrypt: addr=alice@example.com; keydata=abcd\r\nDisposition-Notification-To: alice@example.com\r\n\r\n--bb\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body><script>alert(1)</script><p>Hi &amp; bye</p><a href=\"https://example.com\">link</a></body></html>\r\n--bb\r\nContent-Type: application/octet-stream; name=\"a.bin\"\r\nContent-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n--bb--\r\n";

#[test]
fn eml_family_never_panics() {
    exercise(EML, 900, |s| {
        let _ = parse_mime_message(s);
        let _ = parse_headers(s);
        let _ = html_to_safe_text(s);
        let _ = parse_address_list(s);
        let _ = parse_rfc2822_date(s);
        let _ = parse_authentication_results(s);
        let _ = parse_received_spf(s);
        let _ = parse_dkim_signature_domain(s);
        let _ = parse_arc_header_block(s);
        let _ = parse_pgp_mime(s);
        let _ = parse_autocrypt_header(s);
        let _ = parse_mdn_request(s);
        let _ = extract_links_html(s);
        let _ = extract_links_text(s);
        let _ = parse_delivery_status(s);
        let _ = parse_disposition_notification(s);
        let _ = parse_mbox(s);
        let _ = parse_calendar_invite(s);
    });
}

#[test]
fn json_family_never_panics() {
    let seed = r#"{"capabilities":{"urn:ietf:params:jmap:core":{}},"accounts":{"a1":{"name":"A","isPersonal":true}},"primaryAccounts":{},"username":"u","apiUrl":"https://example.com/jmap","downloadUrl":"https://example.com/dl/{accountId}/{blobId}","uploadUrl":"https://example.com/up/{accountId}","eventSourceUrl":"https://example.com/es","state":"s1","methodResponses":[["Email/get",{"list":[],"state":"s2"},"c1"]],"changed":{"a1":{"Email":"s3"}}}"#;
    exercise(seed, 900, |s| {
        if let Ok(v) = parse_json(s) {
            let _ = v.to_string_pretty();
        }
        let _ = parse_session(s);
        let _ = parse_response(s);
        let _ = parse_state_change(s);
    });
    // Deep nesting must error, not overflow the stack.
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let _ = parse_json(&deep);
    let _ = parse_session(&deep);
}

#[test]
fn sieve_and_regex_never_panic() {
    let seed = "require [\"fileinto\",\"regex\",\"vacation\"];\nif header :regex \"subject\" \"^a.*b$\" { fileinto \"INBOX.x\"; } elsif size :over 100K { discard; } else { vacation :days 1 \"away\"; }\n";
    exercise(seed, 700, |s| {
        let _ = parse_sieve(s);
        let _ = parse_managesieve_capabilities(s);
        let _ = parse_managesieve_response(s);
        let _ = parse_managesieve_listscripts(s);
        if let Ok(re) = Regex::compile(s, true) {
            let _ = re.is_match("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab");
        }
    });
    // Multibyte char straddling the 5-byte `text:` probe offset.
    let _ = parse_sieve("abcd\u{e9} { keep; }");
    // Multibyte text inside a /* */ comment (bytewise scan).
    let _ = parse_sieve("/* caf\u{e9} \u{1f600} */ keep;");
    // Catastrophic-pattern shapes stay bounded.
    for pat in ["(a+)+$", "(a|a)*$", "a{999999}", "((((((((((a))))))))))*$"] {
        if let Ok(re) = Regex::compile(pat, false) {
            let _ = re.is_match(&"a".repeat(200));
        }
    }
}

#[test]
fn xml_and_contacts_never_panic() {
    let xml = "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\" xmlns:card=\"urn:ietf:params:xml:ns:carddav\"><d:response><d:href>/ab/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><card:addressbook/></d:resourcetype><d:getetag>\"e1\"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>";
    exercise(xml, 700, |s| {
        let _ = parse_discovery(s);
        let _ = parse_card_listing(s);
    });
    let vcard = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Alice ü\r\nEMAIL:alice@example.com\r\nTEL:+1-555-0100\r\nEND:VCARD\r\n";
    exercise(vcard, 500, |s| {
        let _ = parse_vcards(s);
        let _ = parse_contacts_csv(s);
    });
    // Entity-expansion / deep-nesting XML must stay bounded.
    let deep = format!("{}x{}", "<a>".repeat(50_000), "</a>".repeat(50_000));
    let _ = parse_discovery(&deep);
    let _ = parse_card_listing(&deep);
}

#[test]
fn protocol_lines_never_panic() {
    let seed = "* 12 FETCH (UID 4294967295 FLAGS (\\Seen \\Flagged) MODSEQ (99999999999999999999))\r\n* VANISHED (EARLIER) 1:4294967295,7:9\r\n* QUOTA \"\" (STORAGE 1024 2048)\r\n* QUOTAROOT INBOX \"\"\r\n250 2.0.0 OK\r\n";
    exercise(seed, 700, |s| {
        let _ = parse_untagged_event(s);
        let _ = parse_uid_set(s);
        let _ = parse_imap_flags(s);
        let _ = parse_quota_response(s);
        let _ = parse_quotaroot_response(s);
        let _ = parse_enhanced_code(250, s);
        let _ = parse_query(s);
    });
    // Hostile UID range expansion is capped.
    assert!(parse_uid_set("1:18446744073709551615").len() <= 100_001);
    // Multibyte char straddling fixed zone-offset slices.
    let _ = parse_rfc2822_date("Sat, 19 Dec 2026 01:00:00 +1\u{e9}2");
}

#[test]
fn trust_and_oauth_never_panic() {
    let seed = "v=BIMI1; l=https://example.com/logo.svg; a=https://example.com/cert.pem\nv=STSv1; id=20261219\nversion: STSv1\nmode: enforce\nmx: *.example.com\nmax_age: 604800\nv=TLSRPTv1; rua=mailto:tls@example.com\nhttps://example.com/cb?code=abc&state=xyz\n";
    exercise(seed, 700, |s| {
        let _ = parse_bimi_record(s);
        let _ = parse_mta_sts_txt(s);
        let _ = parse_mta_sts_policy(s);
        let _ = parse_tls_rpt_record(s);
        let _ = parse_callback(s, "xyz");
        let _ = parse_https_url(s);
        let _ = parse_keyserver_index(s);
    });
}

#[test]
fn raw_bytes_never_panic() {
    // OpenPGP packets/keys and HTTP responses take raw bytes: flip
    // bits in a small valid-ish seed, including length fields that
    // claim far more than the buffer holds.
    let mut seed: Vec<u8> = Vec::new();
    seed.extend_from_slice(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
    seed.extend_from_slice(&[
        0xc6, 0xff, 0xff, 0xff, 0xff, 0x04, 0x00, 0x00, 0x00, 0x00, 0x01,
    ]);
    let mut rng = Rng(0xdead_beef_cafe_f00d);
    for _ in 0..1500 {
        let mut buf = seed.clone();
        for _ in 0..1 + rng.below(6) {
            if buf.is_empty() {
                break;
            }
            let at = rng.below(buf.len());
            match rng.below(3) {
                0 => buf[at] ^= 1u8 << rng.below(8),
                1 => buf[at] = rng.next() as u8,
                _ => buf.truncate(at),
            }
        }
        let _ = parse_packets(&buf);
        let _ = parse_keys(&buf);
        let _ = parse_http_response(&buf);
        let _ = parse_key_http_response(&buf);
        let _ = parse_armor(&String::from_utf8_lossy(&buf));
    }
    // Percent/hex decoders: multibyte char straddling the
    // two-byte hex window must not panic.
    let _ = parse_mime_message(
        "Content-Type: application/octet-stream; name*=utf-8''%a\u{e9}\r\n\r\nx",
    );
    let _ = parse_keyserver_index("pub:ABC:1:4096:1::\nuid:%a\u{e9}:1::\n");
    let _ = HarvestWatermark::deserialize("seen abc a\u{e9}x\n");
    // Armor with a huge claimed body stays capped.
    let _ = parse_armor(&format!(
        "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\n{}\n-----END PGP PUBLIC KEY BLOCK-----\n",
        "QUJD".repeat(1_000_000)
    ));
}

#[test]
fn uncovered_parsers_never_panic() {
    // Second-wave coverage: public parsers the first hostile
    // pass did not reach (decoders, JMAP object parsers, ARC
    // header sets, iTIP handoff, quota batches, label/URL and
    // status-code parsers). Same contract: Ok/Err/Option only.
    let seed = "=?utf-8?Q?caf=C3=A9?= =?iso-8859-1?B?6Q==?= plain\r\nARC-Seal: i=1; a=rsa-sha256; d=example.com; s=sel; cv=none; b=xyz=\r\nhttps://keys.example.com/pks/lookup?op=get\r\nimap:INBOX:12345:678\r\n5.7.26\r\n20261219T010203Z\r\n* QUOTA \"\" (STORAGE 1024 2048)\r\n";
    exercise(seed, 800, |s| {
        let _ = decode_header_value(s);
        let _ = decode_quoted_printable(s, true);
        let _ = decode_quoted_printable(s, false);
        let _ = decode_charset(s.as_bytes(), s);
        let _ = decode_transfer_bytes(s.as_bytes(), Some(s));
        let _ = decode_maybe_armor(s.as_bytes(), ArmorKind::PublicKey);
        let _ = parse_arc_headers(s.lines().filter_map(|l| l.split_once(':')));
        let _ = parse_itip_handoff(s);
        let _ = parse_key_https_url(s);
        let _ = parse_imap_label_identity(s);
        let _ = parse_enhanced_status(s);
        let _ = parse_ics_datetime(s);
        let _ = parse_quota_responses(&[s.to_string()]);
    });
    // A structurally valid iTIP handoff, mutated: the
    // length-prefixed sections must refuse splits/truncation.
    let handoff = "crabby-itip-handoff v1\nstate=blocked\nmethod=REQUEST\nuid=u1\nto=a@example.com\nsubject=Hi\nimip-content-type=text/calendar\ngate=confirm\nimip-body-bytes=4\nbody\nics-bytes=15\nBEGIN:VCALENDAR\n";
    exercise(handoff, 600, |s| {
        let _ = parse_itip_handoff(s);
    });
    // JMAP object parsers over mutated JSON values.
    let jmap = r#"{"id":"mb1","name":"Inbox","role":"inbox","totalEmails":10,"emailIds":["e1"],"email":"a@example.com","created":{"x":{}},"updated":{},"destroyed":[],"oldState":"s1","newState":"s2","changed":{"a1":{}},"subject":"hi","preview":"p"}"#;
    exercise(jmap, 800, |s| {
        if let Ok(v) = parse_json(s) {
            let _ = parse_changes(&v);
            let _ = parse_set_result(&v);
            let _ = parse_mailbox(&v);
            let _ = parse_thread(&v);
            let _ = parse_identity(&v);
            let _ = parse_search_snippet(&v);
        }
    });
    // Key-lookup host rules: label-invalid hosts are refused,
    // an FQDN trailing dot is not.
    for bad in [
        "https://../k",
        "https://-x.example.com/k",
        "https://x-.example.com/k",
        "https://a..example.com/k",
        "https://example/k",
    ] {
        assert!(parse_key_https_url(bad).is_err(), "{bad}");
    }
    assert!(parse_key_https_url("https://keys.example.com./k").is_ok());
    assert!(parse_key_https_url("https://keys.example.com:8443/k").is_ok());
}

#[test]
fn numeric_wraps_never_become_plausible_values() {
    // Persisted store: wrapped port must not dial a real port,
    // wrapped attempts must not reset the retry budget to zero,
    // fractional numbers are not integers.
    let text = r#"{"format":"crabby-mail-store","version":1,
      "accounts":[{"id":"a","imap":{"host":"h","port":66029},"smtp":{"host":"h","port":993.9}}],
      "outbox_queue":[{"id":"q","attempts":4294967296}],
      "pending_appends":[{"id":"p","attempts":8589934593}]}"#;
    let v = parse_json(text).expect("json parses");
    let store = crabby_mail::MailStore::from_json(&v).expect("store parses");
    assert_eq!(store.accounts[0].imap.as_ref().map(|s| s.port), Some(0));
    assert_eq!(store.accounts[0].smtp.as_ref().map(|s| s.port), Some(0));
    assert_eq!(store.outbox_queue[0].attempts, u32::MAX);
    assert_eq!(store.pending_appends[0].attempts, u32::MAX);
    // RFC 2822 dates: impossible/negative/huge fields refused,
    // leap day and leap second still accepted.
    for bad in [
        "31 Feb 2026 10:00:00 +0000",
        "29 Feb 2026 10:00:00 +0000",
        "15 Dec 2026 -1:00:00 +0000",
        "15 Dec 2026 10:-5:00 +0000",
        "15 Dec 99999 10:00:00 +0000",
        "15 Dec -100 10:00:00 +0000",
        "15 Dec 2026 10:00:00 +9960",
        "0 Dec 2026 10:00:00 +0000",
    ] {
        assert_eq!(parse_rfc2822_date(bad), None, "{bad}");
    }
    assert!(parse_rfc2822_date("29 Feb 2028 23:59:60 +0000").is_some());
    assert!(parse_rfc2822_date("15 Dec 26 10:00:00 +0000").is_some());
}
