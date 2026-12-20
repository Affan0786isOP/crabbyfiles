//! Windows Event Log (wevtapi) + macOS unified log (`log show`)
//! backends.
//!
//! Windows reads channels through direct FFI declarations against
//! `wevtapi` (`EvtQuery` / `EvtNext` / `EvtRender` with
//! `EvtRenderEventXml`; no crates, no C compiled) and parses the
//! rendered event XML. Note: `EvtRenderEventXml` yields the structured
//! `<Event>` document, not the localized human message (that needs a
//! publisher-metadata render), so the message is assembled from
//! `<RenderingInfo><Message>` when present, else the `<EventData>`
//! fields — the raw XML is always kept in `Event::raw`.
//!
//! macOS runs `log show --style ndjson --last 10m` with an argument
//! vector and parses the JSON lines.
//!
//! Both are cross-checked for `x86_64-pc-windows-gnu` /
//! `aarch64-apple-darwin` and parser-tested on Linux, but **not yet
//! run on real Windows/macOS hardware**. The Security channel and
//! parts of the unified log need elevation/privacy approval; those
//! failures surface as errors, never as an empty-but-fine list.

use crate::{Event, Level};

// ---------- time helpers ----------

/// Days since 1970-01-01 for a civil date (Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y.clamp(0, 9999);
    let m = m.clamp(1, 12);
    let d = d.clamp(1, 31);
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Parse an ISO-8601-ish timestamp ("2026-12-15T21:33:33.1234567Z",
/// "2026-12-15 21:33:33.123456-0800") to epoch seconds (UTC offset
/// applied when present; naive values treated as UTC for sorting).
pub fn parse_iso8601_epoch(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() < 19 || s.len() > 64 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-'
        || b[7] != b'-'
        || !(b[10] == b'T' || b[10] == b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let mo: u32 = s.get(5..7)?.parse().ok()?;
    let d: u32 = s.get(8..10)?.parse().ok()?;
    let h: i64 = s.get(11..13)?.parse().ok()?;
    let mi: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&mo) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if leap {
                29
            } else {
                28
            }
        }
    };
    if d == 0 || d > dim {
        return None;
    }
    let mut epoch = days_from_civil(y, mo, d)
        .checked_mul(86_400)?
        .checked_add(h * 3600 + mi * 60 + sec)?;
    // UTC offset: trailing Z, or ±HH:MM / ±HHMM after the time part.
    let tail = &s[19..];
    if let Some(pos) = tail.rfind(['+', '-']) {
        let off = &tail[pos..];
        let digits: String = off.chars().filter(|c| c.is_ascii_digit()).collect();
        if !(3..=4).contains(&digits.len()) || off.len() > 6 {
            return None;
        }
        let oh: i64 = digits[..digits.len() - 2].parse().ok()?;
        let om: i64 = digits[digits.len() - 2..].parse().ok()?;
        if oh > 14 || om > 59 {
            return None;
        }
        let delta = oh * 3600 + om * 60;
        epoch = if off.starts_with('+') {
            epoch.checked_sub(delta)?
        } else {
            epoch.checked_add(delta)?
        };
    }
    Some(epoch)
}

// ---------- Windows event XML parser ----------

pub fn xml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find(';') else {
            out.push_str(&rest[at..]);
            return out;
        };
        let entity = &rest[at + 1..at + end];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                if let Some(c) = u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                {
                    out.push(c);
                }
            }
            _ if entity.starts_with('#') => {
                if let Some(c) = entity[1..].parse::<u32>().ok().and_then(char::from_u32) {
                    out.push(c);
                }
            }
            _ => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
        }
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    out
}

/// Text content of the first `<tag ...>...</tag>` (attributes allowed).
fn xml_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let at = xml.find(&open)?;
    let after = &xml[at + open.len()..];
    // Next char must end the tag name (space, '>' or '/').
    match after.chars().next() {
        Some('>') | Some(' ') | Some('\t') | Some('/') => {}
        _ => return None,
    }
    let gt = after.find('>')?;
    if after[..gt].ends_with('/') {
        return Some(String::new());
    }
    let body = &after[gt + 1..];
    let close = format!("</{tag}>");
    let end = body.find(&close)?;
    Some(xml_unescape(body[..end].trim()))
}

/// Attribute value inside the first `<tag ... attr='...'>`.
fn xml_attr(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let open = format!("<{tag}");
    let at = xml.find(&open)?;
    let after = &xml[at..];
    let gt = after.find('>')?;
    let head = &after[..gt];
    for quote in ['\'', '"'] {
        let needle = format!("{attr}={quote}");
        if let Some(pos) = head.find(&needle) {
            let rest = &head[pos + needle.len()..];
            if let Some(end) = rest.find(quote) {
                return Some(xml_unescape(&rest[..end]));
            }
        }
    }
    None
}

/// Windows event Level: 0 LogAlways, 1 Critical, 2 Error, 3 Warning,
/// 4 Information, 5 Verbose.
pub fn windows_level(code: u32) -> Level {
    match code {
        1 => Level::Critical,
        2 => Level::Error,
        3 => Level::Warn,
        5 => Level::Debug,
        _ => Level::Info,
    }
}

/// Parse one `EvtRenderEventXml` document into an [`Event`].
pub fn parse_windows_event_xml(xml: &str, source_id: &str, id: u64) -> Option<Event> {
    if !xml.contains("<Event") {
        return None;
    }
    let provider = xml_attr(xml, "Provider", "Name").unwrap_or_else(|| "Windows".into());
    let event_id = xml_tag_text(xml, "EventID").unwrap_or_default();
    let level = xml_tag_text(xml, "Level")
        .and_then(|v| v.parse::<u32>().ok())
        .map(windows_level)
        .unwrap_or(Level::Info);
    let time_raw = xml_attr(xml, "TimeCreated", "SystemTime").unwrap_or_default();
    let epoch = parse_iso8601_epoch(&time_raw);
    let pid = xml_attr(xml, "Execution", "ProcessID").and_then(|v| v.parse().ok());
    let channel = xml_tag_text(xml, "Channel").unwrap_or_default();

    // Message: RenderingInfo text if the publisher supplied it, else
    // the EventData/UserData fields joined, else a structural summary.
    let message = xml_tag_text(xml, "Message")
        .filter(|m| !m.is_empty())
        .or_else(|| {
            let mut fields = Vec::new();
            let mut rest = xml;
            while let Some(at) = rest.find("<Data") {
                let after = &rest[at..];
                let Some(gt) = after.find('>') else { break };
                let name = xml_attr(after, "Data", "Name");
                let body = &after[gt + 1..];
                let Some(end) = body.find("</Data>") else {
                    break;
                };
                let value = xml_unescape(body[..end].trim());
                if !value.is_empty() {
                    fields.push(match name {
                        Some(n) if !n.is_empty() => format!("{n}={value}"),
                        _ => value,
                    });
                }
                rest = &body[end + 7..];
                if fields.len() >= 12 {
                    break;
                }
            }
            (!fields.is_empty()).then(|| fields.join(" "))
        })
        .unwrap_or_else(|| {
            format!(
                "Event {event_id} from {provider}{}",
                if channel.is_empty() {
                    String::new()
                } else {
                    format!(" ({channel})")
                }
            )
        });
    let message = if event_id.is_empty() {
        message
    } else {
        format!("[{event_id}] {message}")
    };
    Some(Event {
        id,
        time: match epoch {
            Some(e) => crate::format_epoch_utc(e),
            None => time_raw,
        },
        sort_key: epoch.unwrap_or(id as i64),
        level,
        source: source_id.to_string(),
        provider,
        pid,
        message,
        raw: xml.to_string(),
    })
}

// ---------- macOS unified log parser ----------

/// `log show` messageType -> Level. Values seen in ndjson:
/// "Default", "Info", "Debug", "Error", "Fault".
pub fn mac_log_level(message_type: &str) -> Level {
    match message_type {
        "Fault" => Level::Critical,
        "Error" => Level::Error,
        "Debug" => Level::Debug,
        _ => Level::Info,
    }
}

/// Parse `log show --style ndjson` output (one JSON object per line).
/// Reuses the crate's minimal JSON field extraction.
pub fn parse_mac_log_ndjson(text: &str, source_id: &str) -> Vec<Event> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || !line.starts_with('{') {
            continue;
        }
        let message = crate::json_string(line, "eventMessage").unwrap_or_default();
        let message_type = crate::json_string(line, "messageType").unwrap_or_default();
        let timestamp = crate::json_string(line, "timestamp").unwrap_or_default();
        let epoch = parse_iso8601_epoch(&timestamp);
        let provider = crate::json_string(line, "subsystem")
            .filter(|s| !s.is_empty())
            .or_else(|| crate::json_string(line, "process"))
            .unwrap_or_else(|| "macOS".into());
        let pid = crate::json_string(line, "processID").and_then(|v| v.parse().ok());
        let id = out.len() as u64;
        out.push(Event {
            id,
            time: match epoch {
                Some(e) => crate::format_epoch_utc(e),
                None => timestamp,
            },
            sort_key: epoch.unwrap_or(id as i64),
            level: if message_type.is_empty() {
                crate::infer_level(&message)
            } else {
                mac_log_level(&message_type)
            },
            source: source_id.to_string(),
            provider,
            pid,
            message,
            raw: line.to_string(),
        });
    }
    out
}

// ---------- execution ----------

#[cfg(target_os = "macos")]
pub(crate) fn load_mac_unified(limit: usize) -> Result<Vec<Event>, String> {
    // `log show` has no count limit; bound by time window and keep
    // the newest `limit`. 10 minutes of unified log is already a lot.
    let out = crate::run_bounded_cmd(
        "log",
        &["show", "--style", "ndjson", "--last", "10m", "--info"],
        std::time::Duration::from_secs(30),
        16 * 1024 * 1024,
    )
    .map_err(|e| format!("could not run log: {e}"))?;
    if out.timed_out {
        return Err("log show timed out after 30s".into());
    }
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("log show exited with {}", out.status)
        } else {
            format!("log show: {err}")
        });
    }
    let mut events = parse_mac_log_ndjson(&String::from_utf8_lossy(&out.stdout), "mac:unified");
    if events.len() > limit {
        events.drain(..events.len() - limit);
        for (i, e) in events.iter_mut().enumerate() {
            e.id = i as u64;
        }
    }
    Ok(events)
}

#[cfg(windows)]
mod ffi {
    pub type EvtHandle = isize;
    pub const EVT_QUERY_CHANNEL_PATH: u32 = 0x1;
    pub const EVT_QUERY_REVERSE_DIRECTION: u32 = 0x200;
    pub const EVT_RENDER_EVENT_XML: u32 = 1;
    pub const ERROR_NO_MORE_ITEMS: u32 = 259;
    pub const ERROR_ACCESS_DENIED: u32 = 5;

    #[link(name = "wevtapi")]
    extern "system" {
        pub fn EvtQuery(
            session: EvtHandle,
            path: *const u16,
            query: *const u16,
            flags: u32,
        ) -> EvtHandle;
        pub fn EvtNext(
            result_set: EvtHandle,
            event_array_size: u32,
            event_array: *mut EvtHandle,
            timeout: u32,
            flags: u32,
            returned: *mut u32,
        ) -> i32;
        pub fn EvtRender(
            context: EvtHandle,
            fragment: EvtHandle,
            flags: u32,
            buffer_size: u32,
            buffer: *mut u8,
            buffer_used: *mut u32,
            property_count: *mut u32,
        ) -> i32;
        pub fn EvtClose(object: EvtHandle) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetLastError() -> u32;
    }
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(windows)]
struct EvtGuard(ffi::EvtHandle);

#[cfg(windows)]
impl Drop for EvtGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe { ffi::EvtClose(self.0) };
        }
    }
}

#[cfg(windows)]
fn render_event_xml(event: ffi::EvtHandle) -> Option<String> {
    let mut used: u32 = 0;
    let mut props: u32 = 0;
    unsafe {
        ffi::EvtRender(
            0,
            event,
            ffi::EVT_RENDER_EVENT_XML,
            0,
            std::ptr::null_mut(),
            &mut used,
            &mut props,
        );
    }
    if used == 0 || used > 4_194_304 {
        return None;
    }
    let mut buf = vec![0u8; used as usize];
    let ok = unsafe {
        ffi::EvtRender(
            0,
            event,
            ffi::EVT_RENDER_EVENT_XML,
            used,
            buf.as_mut_ptr(),
            &mut used,
            &mut props,
        )
    };
    if ok == 0 {
        return None;
    }
    let wide: Vec<u16> = buf[..(used as usize).min(buf.len())]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let len = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    Some(String::from_utf16_lossy(&wide[..len]))
}

/// Read the newest `limit` events from a channel, oldest first.
#[cfg(windows)]
pub(crate) fn load_windows_channel(channel: &str, limit: usize) -> Result<Vec<Event>, String> {
    let path = wide(channel);
    let query = wide("*");
    let result_set = unsafe {
        ffi::EvtQuery(
            0,
            path.as_ptr(),
            query.as_ptr(),
            ffi::EVT_QUERY_CHANNEL_PATH | ffi::EVT_QUERY_REVERSE_DIRECTION,
        )
    };
    if result_set == 0 {
        let code = unsafe { ffi::GetLastError() };
        return Err(if code == ffi::ERROR_ACCESS_DENIED {
            format!(
                "EvtQuery({channel}): access denied (Win32 error 5). \
                 The {channel} channel usually needs administrator privileges."
            )
        } else {
            format!("EvtQuery({channel}) failed (Win32 error {code})")
        });
    }
    let _guard = EvtGuard(result_set);
    let source_id = format!("win:{channel}");
    let mut newest_first: Vec<Event> = Vec::new();
    while newest_first.len() < limit {
        let want = (limit - newest_first.len()).min(64) as u32;
        let mut handles = vec![0isize; want as usize];
        let mut returned: u32 = 0;
        let ok =
            unsafe { ffi::EvtNext(result_set, want, handles.as_mut_ptr(), 0, 0, &mut returned) };
        if ok == 0 {
            let code = unsafe { ffi::GetLastError() };
            if code == ffi::ERROR_NO_MORE_ITEMS {
                break;
            }
            if newest_first.is_empty() {
                return Err(format!("EvtNext({channel}) failed (Win32 error {code})"));
            }
            break;
        }
        for &handle in &handles[..returned as usize] {
            let _event_guard = EvtGuard(handle);
            if let Some(xml) = render_event_xml(handle) {
                if let Some(ev) = parse_windows_event_xml(&xml, &source_id, 0) {
                    newest_first.push(ev);
                }
            }
        }
        if returned == 0 {
            break;
        }
    }
    newest_first.reverse();
    for (i, e) in newest_first.iter_mut().enumerate() {
        e.id = i as u64;
    }
    Ok(newest_first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso8601_parsing() {
        // 2026-12-15T21:33:33Z
        assert_eq!(
            parse_iso8601_epoch("2026-12-15T21:33:33.1234567Z"),
            Some(days_from_civil(2026, 12, 15) * 86_400 + 21 * 3600 + 33 * 60 + 33)
        );
        assert_eq!(parse_iso8601_epoch("1970-01-01T00:00:00Z"), Some(0));
        // -0800 means local is 8h behind UTC.
        assert_eq!(
            parse_iso8601_epoch("1970-01-01 00:00:00.000000-0800"),
            Some(8 * 3600)
        );
        assert_eq!(parse_iso8601_epoch("nope"), None);
    }

    #[test]
    fn windows_event_xml_fixture() {
        let xml = "\
<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'>\
<System><Provider Name='Microsoft-Windows-Service Control Manager' Guid='{x}'/>\
<EventID Qualifiers='16384'>7036</EventID><Version>0</Version><Level>4</Level>\
<Task>0</Task><Opcode>0</Opcode><Keywords>0x8080000000000000</Keywords>\
<TimeCreated SystemTime='2026-12-15T21:33:33.1234567Z'/>\
<EventRecordID>12345</EventRecordID><Correlation/>\
<Execution ProcessID='812' ThreadID='900'/><Channel>System</Channel>\
<Computer>DESKTOP-1</Computer><Security/></System>\
<EventData><Data Name='param1'>Print Spooler</Data>\
<Data Name='param2'>running</Data></EventData></Event>";
        let ev = parse_windows_event_xml(xml, "win:System", 7).unwrap();
        assert_eq!(ev.id, 7);
        assert_eq!(ev.provider, "Microsoft-Windows-Service Control Manager");
        assert_eq!(ev.level, Level::Info);
        assert_eq!(ev.pid, Some(812));
        assert!(ev.message.contains("[7036]"), "{}", ev.message);
        assert!(
            ev.message.contains("param1=Print Spooler"),
            "{}",
            ev.message
        );
        assert_eq!(ev.time, "2026-12-15 21:33:33 UTC");

        // RenderingInfo message wins when present; entities decode.
        let xml2 = "<Event><System><Provider Name='App'/><EventID>1000</EventID>\
<Level>2</Level><TimeCreated SystemTime='2026-12-15T22:00:00Z'/>\
<Channel>Application</Channel></System>\
<RenderingInfo><Message>Faulting &amp; failing &lt;app&gt;</Message></RenderingInfo></Event>";
        let ev2 = parse_windows_event_xml(xml2, "win:Application", 0).unwrap();
        assert_eq!(ev2.level, Level::Error);
        assert!(
            ev2.message.contains("Faulting & failing <app>"),
            "{}",
            ev2.message
        );

        assert!(parse_windows_event_xml("not xml", "win:System", 0).is_none());
        assert_eq!(windows_level(1), Level::Critical);
        assert_eq!(windows_level(3), Level::Warn);
        assert_eq!(windows_level(5), Level::Debug);
    }

    #[test]
    fn mac_ndjson_fixture() {
        let text = "\
{\"timestamp\":\"2026-12-15 21:33:33.123456-0500\",\"messageType\":\"Error\",\"eventMessage\":\"disk write failed\",\"subsystem\":\"com.apple.kernel\",\"process\":\"kernel\",\"processID\":0}
{\"timestamp\":\"2026-12-15 21:34:00.000000-0500\",\"messageType\":\"Info\",\"eventMessage\":\"started \\\"ok\\\"\",\"subsystem\":\"com.example.app\",\"processID\":4242}
not json
";
        let events = parse_mac_log_ndjson(text, "mac:unified");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].level, Level::Error);
        assert_eq!(events[0].provider, "com.apple.kernel");
        assert_eq!(events[0].message, "disk write failed");
        assert_eq!(events[1].level, Level::Info);
        assert_eq!(events[1].pid, Some(4242));
        assert!(events[1].sort_key > events[0].sort_key);
        assert_eq!(mac_log_level("Fault"), Level::Critical);
        assert_eq!(mac_log_level("Debug"), Level::Debug);
    }
}

#[cfg(test)]
mod chunk3_iso_tests {
    use super::parse_iso8601_epoch;
    #[test]
    fn iso8601_range_and_overflow_validation() {
        assert!(parse_iso8601_epoch("2026-12-15T21:33:33Z").is_some());
        assert!(parse_iso8601_epoch("2024-02-29T00:00:00Z").is_some());
        for bad in [
            "2026-13-01T00:00:00Z",
            "2026-02-30T00:00:00Z",
            "2023-02-29T00:00:00Z",
            "2026-12-15T24:00:00Z",
            "2026-12-15T00:60:00Z",
            "1969-12-31T23:59:59Z",
            "9999-12-31T23:59:59+99:99",
            "2026/12/15T21:33:33Z",
            "2026-12-15T21:33:33+123456789",
        ] {
            assert!(parse_iso8601_epoch(bad).is_none(), "{bad}");
        }
    }
}
