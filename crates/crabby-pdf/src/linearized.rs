//! Linearized ("Fast Web View") dictionary validation
//! (ISO 32000 Annex F).
//!
//! A linearized file puts a linearization parameter dictionary
//! in its first indirect object (entirely within the first
//! 1024 bytes), followed immediately by the first-page
//! cross-reference section — a single subsection with no free
//! entries — the hint stream and the first page's objects;
//! the main cross-reference section (single subsection from
//! object 0, remaining objects only) sits at the end.
//! `startxref` points at the *first-page* section, its
//! trailer `/Prev` points at the main section, and `/T` is
//! the offset of the main table's first entry. Nothing in the
//! dictionary is needed to *read* the document — the xref
//! chain already merges both sections — but a stale or wrong
//! dictionary is exactly what breaks byte-range ("fast web
//! view") readers, and an incrementally updated linearized
//! file keeps the old dictionary while `/L` and `/T` no longer
//! describe the file. So the dictionary is validated and every
//! inconsistency is reported as an honest warning; warnings
//! never block opening, because the document itself may be
//! perfectly readable through the normal xref chain.
//!
//! Checked here: the dictionary really is the first object,
//! `/Linearized` version, `/L` against the actual file length,
//! `/H` hint-stream bounds and that it points at a stream
//! object carrying `/S`, `/O`/`/E`/`/N`/`/T` presence and
//! bounds, `/T` locating the main section's first entry,
//! `startxref` pointing at the first-page section, that
//! section immediately following the dictionary with the
//! Annex F single-subsection/no-free-entries shape, and its
//! trailer `/Prev` pointing at the main section. The scan
//! layer additionally cross-checks `/O` and `/N` against the
//! resolved page tree (see
//! [`Linearization::cross_check_pages`]) and reads either
//! section directly when the xref chain never reaches it.
//!
//! The primary hint stream's page-offset and shared-object
//! hint tables (Annex F.3.1/F.3.2) are also decoded —
//! bit-packed columns, each byte-aligned, FlateDecode via the
//! scan layer's strict stream decoder — and cross-checked:
//! the first-page offset must land on the `/O` object, page
//! lengths must stay inside the file, the first page must
//! reference no shared objects, shared identifiers must index
//! the shared table, and the shared-object section must land
//! on its first object. Hint-table offsets are logical (as if
//! the hint stream were absent), so an offset at or past
//! `/H`'s offset is adjusted by `/H`'s length before use.
//! Decode failures and inconsistencies are warnings, like
//! dictionary problems: the document still opens through the
//! xref chain. `/H`'s length is not equality-checked against
//! the hint dictionary's `/Length` — producers differ on
//! whether it counts the stream data alone, so that check
//! would false-warn.
//!
//! Honest scope: outline/thumbnail/thread/named-destination/
//! form/info/structure hint tables and overflow hint streams
//! are not decoded; shared-object MD5 signatures are skipped
//! over, not verified; content-stream offset/length hints are
//! decoded but not cross-checked (Acrobat writes them as
//! documented placeholders).

/// A linearization parameter dictionary and everything found
/// wrong with it. `None` from [`validate_linearized`] means
/// the file does not claim to be linearized at all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Linearization {
    /// Object number of the linearization dictionary.
    pub dict_object: u32,
    /// `/Linearized` version token (spec defines `1.0`).
    pub version: Option<String>,
    /// `/L`: declared file length in bytes.
    pub file_length: Option<usize>,
    /// `/H[0]`: byte offset of the primary hint stream object.
    pub hint_offset: Option<usize>,
    /// `/H[1]`: declared hint stream length in bytes.
    pub hint_length: Option<usize>,
    /// `/O`: object number of the first page's page dictionary.
    pub first_page_object: Option<u32>,
    /// `/E`: byte offset of the end of the first-page section.
    pub first_page_end: Option<usize>,
    /// `/N`: declared number of pages.
    pub page_count: Option<usize>,
    /// `/T`: byte offset of the first entry of the main
    /// cross-reference table (or of the main cross-reference
    /// stream object), as declared.
    pub main_xref_offset: Option<usize>,
    /// Byte offset of the main cross-reference section itself
    /// (its `xref` keyword or stream object), derived from
    /// `/T`, when `/T` actually locates one.
    pub main_section_offset: Option<usize>,
    /// Byte offset of the first-page cross-reference section
    /// (immediately after the linearization dictionary), when
    /// one is actually there.
    pub first_xref_offset: Option<usize>,
    /// Decoded page-offset + shared-object hint tables, when
    /// the primary hint stream could be read. `None` with a
    /// warning when it could not; semantic inconsistencies in
    /// decoded tables are warnings with the tables present.
    pub hints: Option<HintTables>,
    /// Every inconsistency found, in check order. Empty means
    /// the dictionary accurately describes this file.
    pub warnings: Vec<String>,
}

/// Decoded primary hint stream tables (Annex F.3.1/F.3.2).
/// Byte offsets are adjusted to real file offsets (the
/// logical-offset rule in the module docs).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HintTables {
    /// Adjusted byte offset of the first page's page object.
    pub first_page_offset: usize,
    /// One entry per page, in display order.
    pub pages: Vec<PageHint>,
    /// Denominator for shared-object reference fractions.
    pub shared_denominator: u32,
    /// Object number of the first shared-object-section entry.
    pub first_shared_object: u32,
    /// Adjusted byte offset of that object.
    pub first_shared_offset: usize,
    /// Shared entries located in the first-page section; the
    /// rest form the shared-object section.
    pub shared_first_page_entries: usize,
    /// Shared-object groups; page hints index into this.
    pub shared: Vec<SharedHint>,
}

/// One page's hint entry: how many objects its section holds,
/// how long it is, and which shared groups it references.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageHint {
    pub object_count: usize,
    pub length: usize,
    /// Content-stream offset hint (relative to the page
    /// section; Acrobat writes a placeholder — see module
    /// docs, decoded but not cross-checked).
    pub content_offset: usize,
    pub content_length: usize,
    /// (shared-table index, numerator over
    /// [`HintTables::shared_denominator`]) per reference.
    pub shared_refs: Vec<(usize, u32)>,
}

/// One shared-object group hint entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SharedHint {
    pub object_count: usize,
    pub length: usize,
    /// An MD5 signature follows the entry in the table
    /// (skipped over, not verified).
    pub signature_present: bool,
}

impl Linearization {
    pub fn is_clean(&self) -> bool {
        self.warnings.is_empty()
    }

    /// Cross-check `/O` and `/N` against the resolved page
    /// tree (page object numbers in display order). Called by
    /// the scan/document layers once pages are known; a no-op
    /// when no pages resolved, since the scan error already
    /// covers that failure.
    pub(crate) fn cross_check_pages(&mut self, page_objects: &[u32]) {
        if page_objects.is_empty() {
            return;
        }
        if let Some(o) = self.first_page_object {
            if o != page_objects[0] {
                self.warnings.push(format!(
                    "linearization /O names object {o} as the first page, \
                     but the page tree's first page is object {}",
                    page_objects[0]
                ));
            }
        }
        if let Some(n) = self.page_count {
            if n != page_objects.len() {
                self.warnings.push(format!(
                    "linearization /N declares {n} page(s), \
                     but the page tree has {}",
                    page_objects.len()
                ));
            }
        }
    }
}

/// Validate the linearization dictionary of `data`, when the
/// file claims to be linearized (its first indirect object
/// carries `/Linearized`). A `/Linearized` key in any later
/// object is not a linearization claim and returns `None`.
pub fn validate_linearized(data: &[u8]) -> Option<Linearization> {
    let (dict_object, dict, dict_end) = first_object_dict(data)?;
    find_key(&dict, "/Linearized")?;
    let mut lin = Linearization {
        dict_object,
        ..Linearization::default()
    };
    let mut warn = |msg: String| lin.warnings.push(msg);

    // /Linearized version.
    lin.version = dict_value_token(&dict, "Linearized");
    match lin.version.as_deref() {
        Some("1.0") => {}
        Some(other) => warn(format!(
            "linearization version is {other}, the spec defines 1.0"
        )),
        None => warn("linearization dictionary has no /Linearized version".into()),
    }

    // /L against the actual length. A mismatch is the classic
    // stale-after-incremental-update (or truncated) signature.
    lin.file_length = dict_number(&dict, "L");
    match lin.file_length {
        Some(l) if l == data.len() => {}
        Some(l) => warn(format!(
            "linearization /L declares {l} bytes but the file is {} bytes \
             (stale after an incremental update, or truncated)",
            data.len()
        )),
        None => warn("linearization dictionary is missing /L (file length)".into()),
    }

    // /H [offset length] of the primary hint stream, with an
    // optional second pair for an overflow hint stream
    // (accepted and bounds-checked, not decoded).
    match dict_int_array(&dict, "H").as_deref() {
        Some([offset, length]) | Some([offset, length, _, _]) => {
            let (offset, length) = (*offset, *length);
            if let Some([_, _, o_offset, o_length]) = dict_int_array(&dict, "H").as_deref() {
                if *o_offset >= data.len() || o_offset.saturating_add(*o_length) > data.len() {
                    warn(format!(
                        "linearization /H overflow hint stream \
                         [{o_offset} {o_length}] is outside the {}-byte file",
                        data.len()
                    ));
                } else {
                    warn(
                        "linearization declares an overflow hint stream, \
                         which is not decoded"
                            .into(),
                    );
                }
            }
            lin.hint_offset = Some(offset);
            lin.hint_length = Some(length);
            if offset >= data.len() || offset.saturating_add(length) > data.len() {
                warn(format!(
                    "linearization /H hint stream [{offset} {length}] \
                     is outside the {}-byte file",
                    data.len()
                ));
            } else {
                match object_dict_at(data, offset) {
                    Some(hint_dict) if find_key(&hint_dict, "/S").is_some() => {}
                    Some(_) => warn(format!(
                        "linearization /H points at byte {offset}, whose \
                         dictionary has no /S hint-stream entry"
                    )),
                    None => warn(format!(
                        "linearization /H points at byte {offset}, \
                         which is not an indirect object"
                    )),
                }
            }
        }
        _ => warn("linearization dictionary is missing a usable /H (hint stream)".into()),
    }

    // /O first page object, /E end of first-page section,
    // /N page count, /T main cross-reference offset.
    lin.first_page_object = dict_number(&dict, "O").and_then(|n| u32::try_from(n).ok());
    match lin.first_page_object {
        Some(0) | None => {
            warn("linearization dictionary is missing a usable /O (first page object)".into());
            lin.first_page_object = None;
        }
        Some(_) => {}
    }
    lin.first_page_end = dict_number(&dict, "E");
    match lin.first_page_end {
        Some(e) if e == 0 || e > data.len() => warn(format!(
            "linearization /E {e} is outside the {}-byte file",
            data.len()
        )),
        Some(e) => {
            if let Some(h) = lin.hint_offset {
                if e <= h {
                    warn(format!(
                        "linearization /E {e} ends the first-page section \
                         at or before the hint stream at {h}"
                    ));
                }
            }
        }
        None => warn("linearization dictionary is missing /E (end of first-page section)".into()),
    }
    lin.page_count = dict_number(&dict, "N");
    match lin.page_count {
        Some(0) | None => {
            warn("linearization dictionary is missing a usable /N (page count)".into());
            lin.page_count = None;
        }
        Some(_) => {}
    }
    // Annex F: the dictionary lies entirely within the first
    // 1024 bytes, so a byte-range reader finds it in the
    // first fetch.
    if dict_end > 1024 {
        warn(format!(
            "linearization dictionary ends at byte {dict_end},              past the first 1024 bytes Annex F allows"
        ));
    }
    lin.main_xref_offset = dict_number(&dict, "T");
    match lin.main_xref_offset {
        Some(t) if t >= data.len() => warn(format!(
            "linearization /T {t} is outside the {}-byte file",
            data.len()
        )),
        Some(t) => {
            // /T is the offset of the main table's first entry
            // (or of the main xref stream object); derive the
            // section offset from it.
            lin.main_section_offset = main_section_offset(data, t);
            if lin.main_section_offset.is_none() {
                warn(format!(
                    "linearization /T {t} does not locate the first entry \
                     of a main cross-reference table or stream"
                ));
            } else if let Some(main) = lin.main_section_offset {
                if let Some((subsections, first_start, _)) = table_shape(data, main) {
                    if subsections != 1 || first_start != 0 {
                        warn(format!(
                            "main cross-reference table has {subsections} \
                             subsection(s) starting at object {first_start}; \
                             Annex F requires a single subsection from object 0"
                        ));
                    }
                }
            }
            if let Some(e) = lin.first_page_end {
                if e > t {
                    warn(format!(
                        "linearization /E {e} is past the main \
                         cross-reference section at /T {t}"
                    ));
                }
            }
        }
        None => warn("linearization dictionary is missing /T (main cross-reference offset)".into()),
    }

    // The first-page cross-reference section immediately
    // follows the linearization dictionary (Annex F.3): a
    // single subsection with no free entries, its trailer
    // /Prev pointing at the main section, and startxref
    // pointing at it.
    let mut pos = dict_end;
    while pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if pos < data.len() && points_at_xref(data, pos) {
        lin.first_xref_offset = Some(pos);
        if let Some((subsections, _, free)) = table_shape(data, pos) {
            if subsections != 1 || free > 0 {
                warn(format!(
                    "first-page cross-reference table has {subsections} \
                     subsection(s) and {free} free entr{}; Annex F \
                     requires a single subsection with no free entries",
                    if free == 1 { "y" } else { "ies" }
                ));
            }
        }
        if let (Some(prev), Some(main)) = (section_prev(data, pos), lin.main_section_offset) {
            if prev != main {
                warn(format!(
                    "first-page cross-reference trailer /Prev is {prev}, \
                     but the main section located by /T is at {main}"
                ));
            }
        }
        if let Some(startxref) = last_startxref(data) {
            if startxref != pos {
                warn(format!(
                    "startxref is {startxref} but the first-page \
                     cross-reference section is at {pos} (the file was \
                     incrementally updated after linearization, or \
                     startxref does not follow Annex F)"
                ));
            }
        }
    } else {
        warn(
            "no first-page cross-reference section immediately after \
             the linearization dictionary"
                .into(),
        );
    }

    // Decode and cross-check the hint tables themselves.
    // Needs /N (page entries are count-driven) and /H; when
    // either is unusable the warnings above already say so.
    if let (Some(hint_offset), Some(hint_length), Some(pages)) =
        (lin.hint_offset, lin.hint_length, lin.page_count)
    {
        let (hints, mut hint_warnings) =
            decode_hint_tables(data, hint_offset, hint_length, pages, &lin);
        lin.hints = hints;
        lin.warnings.append(&mut hint_warnings);
    }
    Some(lin)
}

// ---------------------------------------------------------- hint tables

/// Caps against hostile counts: a zero-width column consumes
/// no bits, so counts alone must not drive allocation.
const MAX_HINT_PAGES: usize = 1_000_000;
const MAX_HINT_SHARED: usize = 4_000_000;

/// MSB-first bit reader over a decoded hint stream. Every
/// read is bounds-checked; widths above 32 are refused (the
/// header fields themselves are at most 32 bits).
struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        BitReader { data, bit_pos: 0 }
    }

    fn remaining_bits(&self) -> usize {
        self.data.len() * 8 - self.bit_pos.min(self.data.len() * 8)
    }

    fn get(&mut self, width: u32) -> Result<u64, String> {
        if width > 32 {
            return Err(format!("hint table declares a {width}-bit field"));
        }
        if width as usize > self.remaining_bits() {
            return Err("hint table is truncated".into());
        }
        let mut value = 0u64;
        for _ in 0..width {
            let byte = self.data[self.bit_pos / 8];
            let bit = (byte >> (7 - self.bit_pos % 8)) & 1;
            value = (value << 1) | bit as u64;
            self.bit_pos += 1;
        }
        Ok(value)
    }

    /// Columns are byte-aligned: skip padding to the next
    /// byte boundary (a no-op when already aligned, including
    /// exactly at end of stream).
    fn align(&mut self) {
        self.bit_pos = self.bit_pos.div_ceil(8) * 8;
    }

    fn byte_pos(&self) -> usize {
        self.bit_pos.div_ceil(8)
    }

    /// One bit-packed column of `count` values. The bit
    /// budget is checked before allocating, so a truncated
    /// stream fails instead of allocating on a lying count.
    fn column(&mut self, count: usize, width: u32) -> Result<Vec<u64>, String> {
        if width > 32 {
            return Err(format!("hint table declares a {width}-bit field"));
        }
        let needed = count
            .checked_mul(width as usize)
            .ok_or("hint table column size overflows")?;
        if needed > self.remaining_bits() {
            return Err("hint table is truncated".into());
        }
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            values.push(self.get(width)?);
        }
        self.align();
        Ok(values)
    }
}

/// Extract and filter-decode the primary hint stream object
/// at `offset`, returning (dictionary text, decoded bytes).
fn hint_stream_bytes(data: &[u8], offset: usize) -> Result<(String, Vec<u8>), String> {
    let (_, body_start) = parse_obj_header(
        data.get(offset..)
            .ok_or("hint stream offset is outside the file")?,
    )
    .ok_or("hint stream is not an indirect object")?;
    let body = &data[offset + body_start..];
    let stream_at = find_bytes(body, b"stream").ok_or("hint stream object has no stream")?;
    let dict = latin1(&body[..stream_at]);
    let mut start = stream_at + "stream".len();
    // The stream keyword is followed by CRLF or LF (a lone CR
    // is not a valid EOL here per ISO 32000 7.3.8.1).
    if body[start..].starts_with(b"\r\n") {
        start += 2;
    } else if body.get(start) == Some(&b'\n') {
        start += 1;
    } else {
        return Err("hint stream keyword is not followed by an end-of-line".into());
    }
    let raw = match dict_number(&dict, "Length") {
        Some(length) => body
            .get(start..start.saturating_add(length))
            .ok_or("hint stream /Length runs past the end of the file")?,
        None => {
            let end = find_bytes(&body[start..], b"endstream")
                .ok_or("hint stream has no /Length and no endstream")?;
            let mut raw = &body[start..start + end];
            // The EOL before endstream is not stream data.
            if raw.ends_with(b"\r\n") {
                raw = &raw[..raw.len() - 2];
            } else if raw.ends_with(b"\n") || raw.ends_with(b"\r") {
                raw = &raw[..raw.len() - 1];
            }
            raw
        }
    };
    let decoded = crate::scan::decode_stream_strict(&dict, raw)
        .map_err(|e| format!("hint stream does not decode: {e}"))?;
    Ok((dict, decoded))
}

/// Decode the page-offset and shared-object hint tables and
/// cross-check them against the file. Returns the tables
/// when they structurally decode, plus every warning found;
/// a structural failure is one warning and no tables.
fn decode_hint_tables(
    data: &[u8],
    hint_offset: usize,
    hint_length: usize,
    page_count: usize,
    lin: &Linearization,
) -> (Option<HintTables>, Vec<String>) {
    match decode_hint_tables_inner(data, hint_offset, hint_length, page_count, lin) {
        Ok((tables, warnings)) => (Some(tables), warnings),
        Err(e) => (None, vec![format!("hint stream: {e}")]),
    }
}

fn decode_hint_tables_inner(
    data: &[u8],
    hint_offset: usize,
    hint_length: usize,
    page_count: usize,
    lin: &Linearization,
) -> Result<(HintTables, Vec<String>), String> {
    if page_count > MAX_HINT_PAGES {
        return Err(format!(
            "/N declares {page_count} pages, too many to decode hint tables for"
        ));
    }
    let (dict, stream) = hint_stream_bytes(data, hint_offset)?;
    let shared_at = dict_number(&dict, "S")
        .ok_or("hint stream dictionary is missing /S (shared table offset)")?;
    if shared_at >= stream.len() && !(shared_at == stream.len() && page_count == 0) {
        return Err(format!(
            "hint stream /S {shared_at} is outside the {}-byte decoded stream",
            stream.len()
        ));
    }
    // Logical-to-real offset adjustment (module docs).
    let adjust = |raw: u64| -> usize {
        let raw = raw as usize;
        if raw >= hint_offset {
            raw.saturating_add(hint_length)
        } else {
            raw
        }
    };

    // ---- Page offset hint table (Annex F.3.1) ----
    let mut bits = BitReader::new(&stream);
    let min_nobjects = bits.get(32)?;
    let first_page_raw = bits.get(32)?;
    let nbits_nobjects = bits.get(16)? as u32;
    let min_page_length = bits.get(32)?;
    let nbits_page_length = bits.get(16)? as u32;
    let min_content_offset = bits.get(32)?;
    let nbits_content_offset = bits.get(16)? as u32;
    let min_content_length = bits.get(32)?;
    let nbits_content_length = bits.get(16)? as u32;
    let nbits_nshared = bits.get(16)? as u32;
    let nbits_identifier = bits.get(16)? as u32;
    let nbits_numerator = bits.get(16)? as u32;
    let shared_denominator = bits.get(16)? as u32;

    let delta_nobjects = bits.column(page_count, nbits_nobjects)?;
    let delta_page_length = bits.column(page_count, nbits_page_length)?;
    let nshared = bits.column(page_count, nbits_nshared)?;
    let total_refs: usize = nshared
        .iter()
        .map(|&n| n as usize)
        .try_fold(0usize, usize::checked_add)
        .ok_or("hint table shared-reference count overflows")?;
    if total_refs > MAX_HINT_SHARED {
        return Err(format!(
            "hint table declares {total_refs} shared-object references"
        ));
    }
    let identifiers = bits.column(total_refs, nbits_identifier)?;
    let numerators = bits.column(total_refs, nbits_numerator)?;
    let delta_content_offset = bits.column(page_count, nbits_content_offset)?;
    let delta_content_length = bits.column(page_count, nbits_content_length)?;
    let page_table_end = bits.byte_pos();

    let mut pages = Vec::with_capacity(page_count);
    let mut refs = identifiers.iter().zip(&numerators);
    for i in 0..page_count {
        let shared_refs = (0..nshared[i] as usize)
            .map(|_| {
                let (id, num) = refs.next().expect("column sized by total_refs");
                (*id as usize, *num as u32)
            })
            .collect();
        pages.push(PageHint {
            object_count: (min_nobjects + delta_nobjects[i]) as usize,
            length: (min_page_length + delta_page_length[i]) as usize,
            content_offset: (min_content_offset + delta_content_offset[i]) as usize,
            content_length: (min_content_length + delta_content_length[i]) as usize,
            shared_refs,
        });
    }

    // ---- Shared object hint table (Annex F.3.2) ----
    let mut bits = BitReader::new(&stream[shared_at.min(stream.len())..]);
    let first_shared_object = bits.get(32)? as u32;
    let first_shared_raw = bits.get(32)?;
    let shared_first_page_entries = bits.get(32)? as usize;
    let shared_total = bits.get(32)? as usize;
    let nbits_group_nobjects = bits.get(16)? as u32;
    let min_group_length = bits.get(32)?;
    let nbits_group_length = bits.get(16)? as u32;
    if shared_total > MAX_HINT_SHARED {
        return Err(format!("shared hint table declares {shared_total} entries"));
    }
    let delta_group_length = bits.column(shared_total, nbits_group_length)?;
    // Signature-present flags are one bit each, so the entry
    // count is also bounded by the bits actually present.
    let signature_flags = bits.column(shared_total, 1)?;
    for flag in &signature_flags {
        if *flag == 1 {
            // 128-bit MD5 signature, skipped not verified.
            for _ in 0..4 {
                bits.get(32)?;
            }
        }
    }
    bits.align();
    let group_nobjects = bits.column(shared_total, nbits_group_nobjects)?;
    let shared: Vec<SharedHint> = (0..shared_total)
        .map(|i| SharedHint {
            object_count: group_nobjects[i] as usize + 1,
            length: (min_group_length + delta_group_length[i]) as usize,
            signature_present: signature_flags[i] == 1,
        })
        .collect();

    let tables = HintTables {
        first_page_offset: adjust(first_page_raw),
        pages,
        shared_denominator,
        first_shared_object,
        first_shared_offset: adjust(first_shared_raw),
        shared_first_page_entries,
        shared,
    };

    // ---- Cross-checks (warnings, tables still reported) ----
    let mut warnings = Vec::new();
    let mut warn = |msg: String| warnings.push(msg);
    if shared_at < page_table_end {
        warn(format!(
            "hint stream /S {shared_at} overlaps the page-offset \
             hint table, which ends at {page_table_end}"
        ));
    }
    if let Some(o) = lin.first_page_object {
        match parse_obj_header(data.get(tables.first_page_offset..).unwrap_or(&[])) {
            Some((num, _)) if num == o => {}
            Some((num, _)) => warn(format!(
                "page-offset hint table puts the first page at byte {}, \
                 which is object {num}, not /O object {o}",
                tables.first_page_offset
            )),
            None => warn(format!(
                "page-offset hint table puts the first page at byte {}, \
                 which is not an indirect object",
                tables.first_page_offset
            )),
        }
    }
    if let Some(first) = tables.pages.first() {
        if !first.shared_refs.is_empty() {
            warn(format!(
                "page-offset hint table gives the first page {} shared-object \
                 reference(s); Annex F requires none",
                first.shared_refs.len()
            ));
        }
    }
    // Page sections are consecutive from the first page.
    let mut section_at = tables.first_page_offset;
    for (i, page) in tables.pages.iter().enumerate() {
        if page.object_count == 0 {
            warn(format!(
                "page-offset hint table gives page {} no objects",
                i + 1
            ));
        }
        if page.length == 0 {
            warn(format!(
                "page-offset hint table gives page {} zero length",
                i + 1
            ));
        }
        section_at = section_at.saturating_add(page.length);
        if section_at > data.len() {
            warn(format!(
                "page-offset hint table page lengths run past the \
                 {}-byte file at page {}",
                data.len(),
                i + 1
            ));
            break;
        }
    }
    if tables.shared_first_page_entries > tables.shared.len() {
        warn(format!(
            "shared hint table declares {} first-page entries out of {} total",
            tables.shared_first_page_entries,
            tables.shared.len()
        ));
    }
    for (i, page) in tables.pages.iter().enumerate() {
        for (id, numerator) in &page.shared_refs {
            if *id >= tables.shared.len() {
                warn(format!(
                    "page {} references shared-object index {id}, but the \
                     shared hint table has {} entries",
                    i + 1,
                    tables.shared.len()
                ));
            }
            if tables.shared_denominator == 0 && *numerator > 0 {
                warn(format!(
                    "page {} shared reference has numerator {numerator} \
                     with a zero denominator",
                    i + 1
                ));
            }
        }
    }
    // The shared-object section (entries past the first-page
    // ones) is consecutive from first_shared_offset, whose
    // object must be first_shared_object. A one-page document
    // may carry meaningless values here (Acrobat does), so
    // only check when a section actually exists.
    if tables.shared.len() > tables.shared_first_page_entries {
        match parse_obj_header(data.get(tables.first_shared_offset..).unwrap_or(&[])) {
            Some((num, _)) if num == tables.first_shared_object => {}
            Some((num, _)) => warn(format!(
                "shared hint table puts the shared-object section at byte {}, \
                 which is object {num}, not object {}",
                tables.first_shared_offset, tables.first_shared_object
            )),
            None => warn(format!(
                "shared hint table puts the shared-object section at byte {}, \
                 which is not an indirect object",
                tables.first_shared_offset
            )),
        }
        let mut shared_at = tables.first_shared_offset;
        for entry in &tables.shared[tables.shared_first_page_entries.min(tables.shared.len())..] {
            shared_at = shared_at.saturating_add(entry.length);
            if shared_at > data.len() {
                warn(format!(
                    "shared hint table group lengths run past the {}-byte file",
                    data.len()
                ));
                break;
            }
        }
    }
    Ok((tables, warnings))
}

// ---------------------------------------------------------- parsing helpers

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The file's first indirect object: (number, dictionary text,
/// offset just past `endobj`). Only the head of the file is
/// searched — a linearization dictionary must be the first
/// object, right after the header.
fn first_object_dict(data: &[u8]) -> Option<(u32, String, usize)> {
    let window = data.len().min(4096);
    let mut i = 0;
    while i < window {
        if data[i].is_ascii_digit() && (i == 0 || matches!(data[i - 1], b'\n' | b'\r')) {
            if let Some((num, body_start)) = parse_obj_header(&data[i..]) {
                let body = &data[i + body_start..];
                let end = find_bytes(body, b"endobj")?;
                let dict = latin1(&body[..end]);
                return Some((num, dict, i + body_start + end + "endobj".len()));
            }
        }
        i += 1;
    }
    None
}

/// Dictionary text of the indirect object at an exact offset.
fn object_dict_at(data: &[u8], offset: usize) -> Option<String> {
    let (_, body_start) = parse_obj_header(data.get(offset..)?)?;
    let body = &data[offset + body_start..];
    let end = find_bytes(body, b"endobj")?;
    Some(latin1(&body[..end]))
}

fn parse_obj_header(s: &[u8]) -> Option<(u32, usize)> {
    let text = latin1(&s[..s.len().min(64)]);
    let mut parts = text.split_whitespace();
    let num: u32 = parts.next()?.parse().ok()?;
    let _gen: u32 = parts.next()?.parse().ok()?;
    if parts.next()? != "obj" {
        return None;
    }
    let pos = find_bytes(s, b"obj")? + 3;
    let mut idx = pos;
    while idx < s.len() && matches!(s[idx], b' ' | b'\t' | b'\r' | b'\n') {
        idx += 1;
    }
    Some((num, idx))
}

/// True when `offset` starts a cross-reference table (`xref`)
/// or an indirect cross-reference stream object (`/Type /XRef`
/// or a `/W` entry array in its dictionary).
fn points_at_xref(data: &[u8], offset: usize) -> bool {
    if offset >= data.len() {
        return false;
    }
    let mut pos = offset;
    while pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if data[pos..].starts_with(b"xref") {
        return true;
    }
    match object_dict_at(data, pos) {
        Some(dict) => dict.contains("/XRef") || find_key(&dict, "/W").is_some(),
        None => false,
    }
}

/// Section offset (`xref` keyword or stream object) for a
/// `/T` value: `/T` itself when it points at a section, or
/// the `xref` keyword just before it when `/T` points at the
/// main table's first entry (the Annex F definition), with
/// only a subsection header between keyword and entry.
fn main_section_offset(data: &[u8], t: usize) -> Option<usize> {
    if points_at_xref(data, t) {
        let mut pos = t;
        while pos < data.len() && data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        return Some(pos);
    }
    let window_start = t.saturating_sub(64);
    let window = &data[window_start..t];
    let rel = window.windows(4).rposition(|w| w == b"xref")?;
    let between = &window[rel + 4..];
    // Between keyword and first entry: whitespace and the
    // subsection header's two integers, nothing else.
    if between
        .iter()
        .all(|b| b.is_ascii_whitespace() || b.is_ascii_digit())
        && between.iter().filter(|b| b.is_ascii_digit()).count() >= 2
    {
        Some(window_start + rel)
    } else {
        None
    }
}

/// Shape of a classic cross-reference table at `offset`:
/// (subsection count, first subsection's start object, free
/// entry count). `None` for an xref stream or an unparseable
/// table — shape checks only apply to tables.
fn table_shape(data: &[u8], offset: usize) -> Option<(usize, usize, usize)> {
    let mut pos = offset;
    while pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if !data[pos..].starts_with(b"xref") {
        return None;
    }
    pos += 4;
    let mut subsections = 0usize;
    let mut first_start = 0usize;
    let mut free = 0usize;
    loop {
        let (tok, next) = next_token(data, pos)?;
        pos = next;
        if tok == "trailer" {
            return Some((subsections, first_start, free));
        }
        let start: usize = tok.parse().ok()?;
        let (count_tok, next) = next_token(data, pos)?;
        pos = next;
        let count: usize = count_tok.parse().ok()?;
        if count > 4_000_000 {
            return None;
        }
        if subsections == 0 {
            first_start = start;
        }
        subsections += 1;
        for _ in 0..count {
            let (_off, n1) = next_token(data, pos)?;
            let (_gen, n2) = next_token(data, n1)?;
            let (kind, n3) = next_token(data, n2)?;
            pos = n3;
            if kind == "f" {
                free += 1;
            }
        }
    }
}

/// Whitespace-delimited token at/after `pos`.
fn next_token(data: &[u8], mut pos: usize) -> Option<(String, usize)> {
    while pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if pos >= data.len() {
        return None;
    }
    let start = pos;
    while pos < data.len() && !data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    Some((latin1(&data[start..pos]), pos))
}

/// `/Prev` of the cross-reference section at `offset`: the
/// trailer dictionary of a table, or the stream dictionary of
/// an xref stream. Bounded search so a missing trailer cannot
/// scan the whole file.
fn section_prev(data: &[u8], offset: usize) -> Option<usize> {
    if offset >= data.len() {
        return None;
    }
    let mut pos = offset;
    while pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if data[pos..].starts_with(b"xref") {
        let window = &data[pos..data.len().min(pos + 1_048_576)];
        let trailer_at = find_bytes(window, b"trailer")?;
        let text = latin1(&window[trailer_at..]);
        let dict_at = text.find("<<")?;
        let (dict, _) = extract_balanced_dict(&text[dict_at..])?;
        dict_number(dict, "Prev")
    } else {
        let dict = object_dict_at(data, pos)?;
        dict_number(&dict, "Prev")
    }
}

fn last_startxref(data: &[u8]) -> Option<usize> {
    let mut from = 0;
    let mut last = None;
    while let Some(rel) = find_bytes(&data[from..], b"startxref") {
        let at = from + rel + "startxref".len();
        let text = latin1(&data[at..data.len().min(at + 32)]);
        if let Some(tok) = text.split_whitespace().next() {
            if let Ok(offset) = tok.parse::<usize>() {
                last = Some(offset);
            }
        }
        from = at;
    }
    last
}

/// Byte offset of `/Key` as a whole name token.
fn find_key(dict: &str, key: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(rel) = dict[from..].find(key) {
        let pos = from + rel;
        let after = dict[pos + key.len()..].chars().next();
        match after {
            None => return Some(pos),
            Some(c) if c.is_whitespace() || matches!(c, '[' | '<' | '(' | '/' | '>') => {
                return Some(pos)
            }
            _ => from = pos + key.len(),
        }
    }
    None
}

fn dict_number(dict: &str, key: &str) -> Option<usize> {
    let pos = find_key(dict, &format!("/{key}"))?;
    let rest = dict[pos + key.len() + 1..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn dict_value_token(dict: &str, key: &str) -> Option<String> {
    let pos = find_key(dict, &format!("/{key}"))?;
    dict[pos + key.len() + 1..]
        .split_whitespace()
        .next()
        .map(|t| t.trim_end_matches(['>', '/']).to_string())
}

/// `/Key [a b ...]` as an array of integers.
fn dict_int_array(dict: &str, key: &str) -> Option<Vec<usize>> {
    let pos = find_key(dict, &format!("/{key}"))?;
    let rest = dict[pos + key.len() + 1..].trim_start();
    let arr = rest.strip_prefix('[')?;
    let end = arr.find(']')?;
    arr[..end]
        .split_whitespace()
        .map(|t| t.parse::<usize>().ok())
        .collect()
}

/// Balanced `<< ... >>` at the start of `s` (literal strings
/// skipped as units). Same contract as the scan layer's.
fn extract_balanced_dict(s: &str) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    if !s.starts_with("<<") {
        return None;
    }
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => {
                i += 1;
                let mut string_depth = 1usize;
                while i < bytes.len() && string_depth > 0 {
                    match bytes[i] {
                        b'\\' => i += 1,
                        b'(' => string_depth += 1,
                        b')' => string_depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') => {
                depth += 1;
                i += 2;
            }
            b'>' if bytes.get(i + 1) == Some(&b'>') => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return Some((&s[..i], i));
                }
            }
            b'<' => {
                while i < bytes.len() && bytes[i] != b'>' {
                    i += 1;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replace the fixed-width digits after `key` in the
    /// linearization dictionary with `value` (same width, so
    /// no offset in the file shifts).
    fn patch_lin_number(pdf: &mut [u8], key: &str, value: usize) {
        // Byte offsets, not string indices: the binary header
        // comment makes latin-1/lossy string indices drift.
        let at = find_bytes(pdf, key.as_bytes()).unwrap() + key.len();
        let digits_start = at
            + pdf[at..]
                .iter()
                .take_while(|b| b.is_ascii_whitespace())
                .count();
        let width = pdf[digits_start..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let patched = format!("{value:0width$}");
        assert_eq!(patched.len(), width, "value must fit the field");
        pdf[digits_start..digits_start + width].copy_from_slice(patched.as_bytes());
    }

    #[test]
    fn sample_linearization_is_clean() {
        let pdf = crate::sample::linearized_sample_pdf();
        let lin = validate_linearized(&pdf).expect("linearized sample");
        assert!(lin.is_clean(), "{:?}", lin.warnings);
        assert_eq!(lin.dict_object, 6);
        assert_eq!(lin.version.as_deref(), Some("1.0"));
        assert_eq!(lin.file_length, Some(pdf.len()));
        assert_eq!(lin.first_page_object, Some(9));
        assert_eq!(lin.page_count, Some(2));
        // /H length counts the whole hint object, ending at /E.
        assert_eq!(
            lin.hint_offset.unwrap() + lin.hint_length.unwrap(),
            lin.first_page_end.unwrap()
        );
        // Hint tables decode and describe the sample layout:
        // page 1 objects 9-11, page 2 objects 1-2 referencing
        // shared entry 0 (the font, object 11).
        let hints = lin.hints.as_ref().expect("hint tables decoded");
        assert_eq!(hints.pages.len(), 2);
        assert_eq!(hints.pages[0].object_count, 3);
        assert_eq!(hints.pages[1].object_count, 2);
        assert!(hints.pages[0].shared_refs.is_empty());
        assert_eq!(hints.pages[1].shared_refs, vec![(0, 0)]);
        assert_eq!(hints.shared.len(), 1);
        assert_eq!(hints.shared[0].object_count, 1);
        assert_eq!(hints.first_shared_object, 11);
        assert_eq!(hints.shared_first_page_entries, 1);
        // First page section ends where page 2 begins (/E).
        assert_eq!(
            hints.first_page_offset + hints.pages[0].length,
            lin.first_page_end.unwrap()
        );
        assert!(lin.first_xref_offset.is_some());
        assert!(lin.main_xref_offset.unwrap() > lin.first_xref_offset.unwrap());
        assert!(lin.first_page_end.unwrap() < lin.main_xref_offset.unwrap());
    }

    #[test]
    fn non_linearized_files_claim_nothing() {
        assert!(validate_linearized(&crate::sample::sample_pdf()).is_none());
        assert!(validate_linearized(&crate::sample::compressed_sample_pdf()).is_none());
        assert!(validate_linearized(&crate::sample::hybrid_sample_pdf()).is_none());
        assert!(validate_linearized(b"not a pdf").is_none());
    }

    #[test]
    fn stale_length_and_main_xref_are_warnings() {
        // Incremental update appended after linearization: /L
        // and startxref no longer describe the linearized
        // layout.
        let mut pdf = crate::sample::linearized_sample_pdf();
        let first_xref = validate_linearized(&pdf)
            .unwrap()
            .first_xref_offset
            .unwrap();
        let update_at = pdf.len();
        pdf.extend_from_slice(b"5 0 obj\n<< /Title (Updated title) >>\nendobj\n");
        let xref_at = pdf.len();
        pdf.extend_from_slice(
            format!(
                "xref\n5 1\n{update_at:010} 00000 n \n\
                 trailer\n<< /Size 13 /Root 7 0 R /Info 5 0 R /Prev {first_xref} >>\n\
                 startxref\n{xref_at}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let lin = validate_linearized(&pdf).unwrap();
        assert!(
            lin.warnings.iter().any(|w| w.contains("/L declares")),
            "{:?}",
            lin.warnings
        );
        assert!(
            lin.warnings.iter().any(|w| w.contains("startxref")),
            "{:?}",
            lin.warnings
        );
    }

    #[test]
    fn wrong_hint_first_page_and_page_count_are_warnings() {
        let mut pdf = crate::sample::linearized_sample_pdf();
        patch_lin_number(&mut pdf, "/H [", 999_999);
        let lin = validate_linearized(&pdf).unwrap();
        assert!(
            lin.warnings.iter().any(|w| w.contains("/H")),
            "{:?}",
            lin.warnings
        );

        let mut pdf = crate::sample::linearized_sample_pdf();
        patch_lin_number(&mut pdf, "/T ", 20);
        let lin = validate_linearized(&pdf).unwrap();
        assert!(
            lin.warnings.iter().any(|w| w.contains("/T")),
            "{:?}",
            lin.warnings
        );

        // /O and /N are cross-checked against the page tree.
        let mut lin = validate_linearized(&crate::sample::linearized_sample_pdf()).unwrap();
        lin.cross_check_pages(&[9, 1]);
        assert!(lin.is_clean(), "{:?}", lin.warnings);
        let mut pdf = crate::sample::linearized_sample_pdf();
        patch_lin_number(&mut pdf, "/O ", 8);
        patch_lin_number(&mut pdf, "/N ", 7);
        let mut lin = validate_linearized(&pdf).unwrap();
        lin.cross_check_pages(&[9, 1]);
        assert!(
            lin.warnings.iter().any(|w| w.contains("/O names object 8")),
            "{:?}",
            lin.warnings
        );
        assert!(
            lin.warnings.iter().any(|w| w.contains("/N declares 7")),
            "{:?}",
            lin.warnings
        );
    }

    /// Byte range of the sample's hint stream data.
    fn hint_data_range(pdf: &[u8]) -> std::ops::Range<usize> {
        let obj = find_bytes(pdf, b"12 0 obj").unwrap();
        let stream = obj + find_bytes(&pdf[obj..], b"stream\n").unwrap() + "stream\n".len();
        let end = stream + find_bytes(&pdf[stream..], b"\nendstream").unwrap();
        stream..end
    }

    #[test]
    fn corrupt_hint_tables_warn_but_never_panic() {
        let pdf = crate::sample::linearized_sample_pdf();
        let range = hint_data_range(&pdf);

        // Zero-filled placeholder tables (the old fixture):
        // decode or cross-check must complain, not pass clean.
        let mut zeroed = pdf.clone();
        zeroed[range.clone()].fill(0);
        let lin = validate_linearized(&zeroed).unwrap();
        assert!(
            lin.warnings.iter().any(|w| w.contains("hint")),
            "{:?}",
            lin.warnings
        );

        // Corrupt the first-page offset (header item 2, bytes
        // 4..8 of the stream): cross-check names the mismatch.
        let mut moved = pdf.clone();
        moved[range.start + 7] ^= 0xFF;
        let lin = validate_linearized(&moved).unwrap();
        assert!(
            lin.warnings
                .iter()
                .any(|w| w.contains("page-offset hint table puts the first page")),
            "{:?}",
            lin.warnings
        );

        // Every single-byte mutation of the hint stream, and
        // every truncation of the file, must be handled
        // without panicking (parsers are attack surface).
        for at in range.clone() {
            let mut mutated = pdf.clone();
            mutated[at] ^= 0xFF;
            let _ = validate_linearized(&mutated);
        }
        for end in 0..pdf.len() {
            let _ = validate_linearized(&pdf[..end]);
        }
    }

    #[test]
    fn flate_hint_stream_decodes() {
        // Wrap the sample's hint tables in a stored-block zlib
        // stream behind /FlateDecode and decode them through
        // the same path a compressed producer file takes.
        let pdf = crate::sample::linearized_sample_pdf();
        let range = hint_data_range(&pdf);
        let tables = &pdf[range.clone()];
        let mut zlib = vec![0x78, 0x01, 0x01];
        zlib.extend_from_slice(&(tables.len() as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(tables.len() as u16)).to_le_bytes());
        zlib.extend_from_slice(tables);
        let (mut a, mut b) = (1u32, 0u32);
        for byte in tables {
            a = (a + *byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());

        // /S value copied from the sample's hint dictionary.
        let dict_at = find_bytes(&pdf, b"12 0 obj").unwrap();
        let dict = latin1(&pdf[dict_at..range.start]);
        let shared_at = dict_number(&dict, "S").unwrap();
        let mut data = format!(
            "12 0 obj\n<< /Length {} /S {shared_at} /Filter /FlateDecode >>\nstream\n",
            zlib.len()
        )
        .into_bytes();
        data.extend_from_slice(&zlib);
        data.extend_from_slice(b"\nendstream\nendobj\n");

        let lin = Linearization::default();
        let (tables, warnings) = decode_hint_tables(&data, 0, data.len(), 2, &lin);
        let tables = tables.expect("flate hint tables decode");
        assert_eq!(tables.pages.len(), 2);
        assert_eq!(tables.shared.len(), 1);
        // Offsets describe the sample file, not this fragment,
        // so cross-check warnings are expected; decode is the
        // point here.
        assert!(!warnings.is_empty());
    }
}
