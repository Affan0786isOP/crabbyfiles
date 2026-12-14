//! TrueType font parsing (std only).
//!
//! Supports TrueType-flavored OpenType fonts (glyf outlines), including
//! individual faces of TrueType Collections (`.ttc` / `.otc`, `ttcf`
//! header) — the packaging Windows and macOS use for their CJK fonts
//! (Microsoft YaHei, Yu Gothic, SimSun, PingFang, ...). Faces of one
//! collection share a single copy of the file bytes. CFF-flavored
//! fonts/faces (`OTTO`, e.g. the CID-keyed faces in Linux's
//! NotoSansCJK `.ttc`) parse through [`crate::cff`]; only CFF2
//! (variable) is rejected with [`FontError::UnsupportedFlavor`].

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

/// A glyph index within a font. Glyph 0 is `.notdef`.
pub type GlyphId = u16;

/// One outline point, in font units, y-axis pointing up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    /// True for on-curve points, false for quadratic Bézier control points.
    pub on_curve: bool,
}

/// A closed contour of a glyph outline.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contour {
    pub points: Vec<Point>,
}

/// A glyph outline: a set of closed contours in font units (y up).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outline {
    pub contours: Vec<Contour>,
}

impl Outline {
    pub fn is_empty(&self) -> bool {
        self.contours.iter().all(|c| c.points.is_empty())
    }

    /// Bounding box `(x_min, y_min, x_max, y_max)` in font units, if non-empty.
    pub fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let mut bounds: Option<(f32, f32, f32, f32)> = None;
        for contour in &self.contours {
            for p in &contour.points {
                bounds = Some(match bounds {
                    None => (p.x, p.y, p.x, p.y),
                    Some((x0, y0, x1, y1)) => (x0.min(p.x), y0.min(p.y), x1.max(p.x), y1.max(p.y)),
                });
            }
        }
        bounds
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontError {
    /// Data ended before a required structure could be read.
    UnexpectedEof,
    /// Not a TrueType/OpenType font (bad sfnt version).
    BadMagic,
    /// Unsupported flavor (CFF2 variable fonts).
    UnsupportedFlavor,
    /// A required table is missing; payload is the table tag.
    MissingTable(&'static str),
    /// A table is present but internally inconsistent.
    Malformed(&'static str),
}

impl fmt::Display for FontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FontError::UnexpectedEof => write!(f, "unexpected end of font data"),
            FontError::BadMagic => write!(f, "not a TrueType/OpenType font"),
            FontError::UnsupportedFlavor => {
                write!(f, "unsupported font flavor (CFF2)")
            }
            FontError::MissingTable(tag) => write!(f, "missing required table {tag}"),
            FontError::Malformed(what) => write!(f, "malformed font: {what}"),
        }
    }
}

impl std::error::Error for FontError {}

type Result<T> = std::result::Result<T, FontError>;

/// Big-endian reader over a byte slice with bounds checking.
struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data }
    }
    fn u8(&self, off: usize) -> Result<u8> {
        self.data.get(off).copied().ok_or(FontError::UnexpectedEof)
    }
    fn i8(&self, off: usize) -> Result<i8> {
        Ok(self.u8(off)? as i8)
    }
    fn u16(&self, off: usize) -> Result<u16> {
        let b = self
            .data
            .get(off..off + 2)
            .ok_or(FontError::UnexpectedEof)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn i16(&self, off: usize) -> Result<i16> {
        Ok(self.u16(off)? as i16)
    }
    fn u32(&self, off: usize) -> Result<u32> {
        let b = self
            .data
            .get(off..off + 4)
            .ok_or(FontError::UnexpectedEof)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    /// F2DOT14 fixed-point value.
    fn f2dot14(&self, off: usize) -> Result<f32> {
        Ok(self.i16(off)? as f32 / 16384.0)
    }
}

/// A parsed TrueType font. Owns the font bytes, shared (`Arc`) between
/// faces unpacked from the same collection so a multi-face `.ttc` is
/// held in memory once, not once per face.
pub struct Font {
    data: Arc<Vec<u8>>,
    /// Index of this face within its collection (0 for a plain font).
    face_index: usize,
    tables: HashMap<[u8; 4], (usize, usize)>, // tag -> (offset, length)
    units_per_em: u16,
    num_glyphs: u16,
    index_to_loc_format: i16,
    num_h_metrics: u16,
    ascender: i16,
    descender: i16,
    line_gap: i16,
    /// Offset of the chosen cmap subtable.
    cmap_offset: usize,
    cmap_format: u16,
    /// Parsed CFF table when outlines are Type 2 charstrings
    /// instead of `glyf` (offsets relative to the table start).
    cff: Option<crate::cff::Cff>,
}

/// Face offsets of a TrueType Collection (`ttcf`), or `None` when the
/// bytes are a plain single font. Validates the header: version 1.x/2.x,
/// a sane face count, and every offset pointing inside the file.
/// Table offsets inside a collection are absolute (from the start of
/// the file), and faces commonly share tables, so a face parses
/// exactly like a plain font once its directory offset is known.
fn collection_offsets(bytes: &[u8]) -> Result<Option<Vec<usize>>> {
    let r = Reader::new(bytes);
    if bytes.len() < 4 || &bytes[..4] != b"ttcf" {
        return Ok(None);
    }
    let major = r.u16(4)?;
    if major != 1 && major != 2 {
        return Err(FontError::Malformed("unsupported ttcf version"));
    }
    let num_fonts = r.u32(8)? as usize;
    // Real collections hold a handful of faces (Noto CJK: 10); the cap
    // keeps a corrupt count from forcing a huge allocation.
    if num_fonts == 0 || num_fonts > 256 {
        return Err(FontError::Malformed("implausible ttcf face count"));
    }
    let mut offsets = Vec::with_capacity(num_fonts);
    for i in 0..num_fonts {
        let offset = r.u32(12 + i * 4)? as usize;
        // Each offset must leave room for an sfnt offset table.
        if offset.checked_add(12).map_or(true, |end| end > bytes.len()) {
            return Err(FontError::Malformed("ttcf face offset past end of file"));
        }
        offsets.push(offset);
    }
    Ok(Some(offsets))
}

impl Font {
    /// Parse a TrueType font from raw bytes (`.ttf`, TrueType-flavored
    /// `.otf`, or a `.ttc` collection). For a collection this loads the
    /// first face that parses; use [`Font::load_face`] /
    /// [`Font::load_faces`] to address faces explicitly.
    pub fn load(bytes: Vec<u8>) -> Result<Font> {
        let data = Arc::new(bytes);
        match collection_offsets(&data)? {
            None => Self::parse(data, 0, 0),
            Some(offsets) => {
                let mut last_err = FontError::Malformed("empty ttcf collection");
                for (index, &offset) in offsets.iter().enumerate() {
                    match Self::parse(Arc::clone(&data), offset, index) {
                        Ok(font) => return Ok(font),
                        Err(e) => last_err = e,
                    }
                }
                Err(last_err)
            }
        }
    }

    /// Number of faces in the font bytes: the `ttcf` face count for a
    /// collection, 1 for a plain font. Errors only on a malformed
    /// collection header; individual faces may still fail to parse
    /// (e.g. CFF faces).
    pub fn face_count(bytes: &[u8]) -> Result<usize> {
        Ok(collection_offsets(bytes)?.map_or(1, |offsets| offsets.len()))
    }

    /// Parse face `index` of a collection (index 0 for a plain font).
    /// Strict: a corrupt face errors even if siblings parse.
    pub fn load_face(bytes: Vec<u8>, index: usize) -> Result<Font> {
        let data = Arc::new(bytes);
        match collection_offsets(&data)? {
            None if index == 0 => Self::parse(data, 0, 0),
            None => Err(FontError::Malformed("face index out of range")),
            Some(offsets) => {
                let &offset = offsets
                    .get(index)
                    .ok_or(FontError::Malformed("face index out of range"))?;
                Self::parse(data, offset, index)
            }
        }
    }

    /// Parse every loadable face of a collection (one face for a plain
    /// font), skipping corrupt faces and duplicate directory
    /// offsets. All returned faces share one copy of the file bytes;
    /// each keeps its collection index in [`Font::face_index`].
    pub fn load_faces(bytes: Vec<u8>) -> Vec<Font> {
        let data = Arc::new(bytes);
        let offsets = match collection_offsets(&data) {
            Ok(Some(offsets)) => offsets,
            Ok(None) => vec![0],
            Err(_) => return Vec::new(),
        };
        let mut seen = std::collections::HashSet::new();
        let mut faces = Vec::new();
        for (index, offset) in offsets.into_iter().enumerate() {
            if !seen.insert(offset) {
                continue;
            }
            if let Ok(font) = Self::parse(Arc::clone(&data), offset, index) {
                faces.push(font);
            }
        }
        faces
    }

    /// Index of this face within its collection (0 for a plain font).
    pub fn face_index(&self) -> usize {
        self.face_index
    }

    /// Parse the sfnt directory at `base` (0 for a plain font, the
    /// face's directory offset inside a collection). Table record
    /// offsets are absolute from the start of `data` in both cases.
    fn parse(data: Arc<Vec<u8>>, base: usize, face_index: usize) -> Result<Font> {
        let r = Reader::new(&data);
        let sfnt_version = r.u32(base)?;
        match sfnt_version {
            0x0001_0000 | 0x7472_7565 /* 'true' */ | 0x7479_7031 /* 'typ1' */
            | 0x4F54_544F /* 'OTTO' (CFF outlines) */ => {}
            _ => return Err(FontError::BadMagic),
        }
        let num_tables = r.u16(base + 4)? as usize;
        let mut tables = HashMap::new();
        for i in 0..num_tables {
            let rec = base + 12 + i * 16;
            let tag = [r.u8(rec)?, r.u8(rec + 1)?, r.u8(rec + 2)?, r.u8(rec + 3)?];
            let offset = r.u32(rec + 8)? as usize;
            let length = r.u32(rec + 12)? as usize;
            if offset
                .checked_add(length)
                .map_or(true, |end| end > data.len())
            {
                return Err(FontError::Malformed("table extends past end of file"));
            }
            tables.insert(tag, (offset, length));
        }

        let table = |tag: &'static str| -> Result<(usize, usize)> {
            let key: [u8; 4] = tag.as_bytes().try_into().unwrap();
            tables
                .get(&key)
                .copied()
                .ok_or(FontError::MissingTable(tag))
        };

        let (head, _) = table("head")?;
        let units_per_em = r.u16(head + 18)?;
        if units_per_em == 0 {
            return Err(FontError::Malformed("unitsPerEm is zero"));
        }
        let index_to_loc_format = r.i16(head + 50)?;

        let (hhea, _) = table("hhea")?;
        let ascender = r.i16(hhea + 4)?;
        let descender = r.i16(hhea + 6)?;
        let line_gap = r.i16(hhea + 8)?;
        let num_h_metrics = r.u16(hhea + 34)?;

        let (maxp, _) = table("maxp")?;
        let num_glyphs = r.u16(maxp + 4)?;

        // Validate presence of tables we rely on later. Color-bitmap fonts
        // (CBDT/CBLC, e.g. Noto Color Emoji) have no glyf outlines; they
        // still load for cmap/advance/fallback purposes and rasterize to
        // empty until CBDT decoding lands.
        table("hmtx")?;
        // Outlines come from glyf, CFF charstrings, or (color emoji)
        // CBDT bitmaps. A font with none of them cannot render.
        let cff = if tables.contains_key(b"glyf") || tables.contains_key(b"CBDT") {
            if !tables.contains_key(b"CBDT") {
                table("loca")?;
            }
            None
        } else if let Some(&(off, len)) = tables.get(b"CFF ") {
            Some(crate::cff::Cff::parse(&data[off..off + len])?)
        } else {
            return Err(FontError::MissingTable("glyf/CFF"));
        };
        let (cmap, _) = table("cmap")?;
        let (cmap_offset, cmap_format) = choose_cmap(&r, cmap)?;

        Ok(Font {
            data,
            face_index,
            tables,
            units_per_em,
            num_glyphs,
            index_to_loc_format,
            num_h_metrics,
            ascender,
            descender,
            line_gap,
            cmap_offset,
            cmap_format,
            cff,
        })
    }

    pub fn units_per_em(&self) -> u16 {
        self.units_per_em
    }
    pub fn num_glyphs(&self) -> u16 {
        self.num_glyphs
    }
    /// Typographic ascender in font units.
    pub fn ascender(&self) -> i16 {
        self.ascender
    }
    /// Typographic descender in font units (negative).
    pub fn descender(&self) -> i16 {
        self.descender
    }
    pub fn line_gap(&self) -> i16 {
        self.line_gap
    }

    /// True if the font carries the given table (e.g. `b"fvar"`, `b"CBDT"`).
    pub fn has_table(&self, tag: &[u8; 4]) -> bool {
        self.tables.contains_key(tag)
    }

    /// True for color-bitmap fonts (CBDT/CBLC) with no glyf outlines.
    pub fn is_color_bitmap(&self) -> bool {
        self.has_table(b"CBDT")
    }

    /// Raw bytes of a table by tag (GSUB/GPOS/kern for the shaping layer).
    pub(crate) fn table_data(&self, tag: &[u8; 4]) -> Option<&[u8]> {
        let (off, len) = self.tables.get(tag).copied()?;
        self.data.get(off..off + len)
    }

    fn table_offset(&self, tag: &[u8; 4]) -> usize {
        self.tables.get(tag).map(|t| t.0).unwrap_or(0)
    }

    /// Map a character to a glyph id. Returns 0 (`.notdef`) when unmapped.
    pub fn glyph_id(&self, ch: char) -> GlyphId {
        let r = Reader::new(&self.data);
        let cp = ch as u32;
        let gid = match self.cmap_format {
            4 => cmap_format4(&r, self.cmap_offset, cp),
            12 => cmap_format12(&r, self.cmap_offset, cp),
            _ => None,
        };
        gid.unwrap_or(0)
    }

    /// True if `ch` maps to a real (non-.notdef) glyph.
    pub fn has_glyph(&self, ch: char) -> bool {
        self.glyph_id(ch) != 0
    }

    /// Code-point ranges covered by the chosen cmap subtable, sorted and
    /// merged. Used by the fallback layer to pick a font without probing
    /// every character. Format 4 segments whose glyphs are all .notdef
    /// may over-report slightly; `has_glyph` is the exact check.
    pub fn coverage(&self) -> Vec<(u32, u32)> {
        let r = Reader::new(&self.data);
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        match self.cmap_format {
            4 => {
                let sub = self.cmap_offset;
                if let Ok(seg2) = r.u16(sub + 6) {
                    let seg_count = (seg2 / 2) as usize;
                    let end_codes = sub + 14;
                    let start_codes = end_codes + 2 * seg_count + 2;
                    for seg in 0..seg_count {
                        if let (Ok(end), Ok(start)) =
                            (r.u16(end_codes + seg * 2), r.u16(start_codes + seg * 2))
                        {
                            if start <= end && end != 0xFFFF {
                                ranges.push((start as u32, end as u32));
                            }
                        }
                    }
                }
            }
            12 => {
                let sub = self.cmap_offset;
                if let Ok(num) = r.u32(sub + 12) {
                    for i in 0..num as usize {
                        let rec = sub + 16 + i * 12;
                        if let (Ok(start), Ok(end)) = (r.u32(rec), r.u32(rec + 4)) {
                            if start <= end {
                                ranges.push((start, end));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (s, e) in ranges {
            match merged.last_mut() {
                Some(last) if s <= last.1.saturating_add(1) => last.1 = last.1.max(e),
                _ => merged.push((s, e)),
            }
        }
        merged
    }

    /// A `name` table string by name ID (1 = family, 2 = subfamily,
    /// 4 = full name, 6 = PostScript name, 16/17 = typographic family/
    /// subfamily, 256+ = variation axes/instances). Prefers Windows
    /// UTF-16BE English, then Unicode, then Mac Roman (ASCII subset).
    pub fn name_string(&self, name_id: u16) -> Option<String> {
        let name = self.table_data(b"name")?;
        let r = Reader::new(name);
        let count = r.u16(2).ok()? as usize;
        let storage = r.u16(4).ok()? as usize;
        let mut best: Option<(u32, String)> = None;
        for i in 0..count {
            let rec = 6 + i * 12;
            let (platform, encoding, language, id, len, off) = (
                r.u16(rec).ok()?,
                r.u16(rec + 2).ok()?,
                r.u16(rec + 4).ok()?,
                r.u16(rec + 6).ok()?,
                r.u16(rec + 8).ok()? as usize,
                r.u16(rec + 10).ok()? as usize,
            );
            if id != name_id {
                continue;
            }
            let bytes = name.get(storage + off..storage + off + len)?;
            let (score, text) = match (platform, encoding) {
                (3, 10) | (3, 1) | (0, _) => {
                    let units: Vec<u16> = bytes
                        .chunks_exact(2)
                        .map(|c| u16::from_be_bytes([c[0], c[1]]))
                        .collect();
                    let score = if platform == 3 && language == 0x0409 {
                        30
                    } else if platform == 3 {
                        20
                    } else {
                        10
                    };
                    (score, String::from_utf16_lossy(&units))
                }
                (1, 0) => (5, bytes.iter().map(|&b| b as char).collect()),
                _ => continue,
            };
            if best.as_ref().map_or(true, |(s, _)| score > *s) {
                best = Some((score, text));
            }
        }
        best.map(|(_, t)| t)
    }

    /// Typographic family name (name ID 16, falling back to 1).
    pub fn family_name(&self) -> Option<String> {
        self.name_string(16).or_else(|| self.name_string(1))
    }

    /// Full font name (name ID 4).
    pub fn full_name(&self) -> Option<String> {
        self.name_string(4)
    }

    /// Horizontal advance width of a glyph, in font units.
    pub fn advance(&self, glyph: GlyphId) -> f32 {
        let r = Reader::new(&self.data);
        let hmtx = self.table_offset(b"hmtx");
        let idx = (glyph.min(self.num_h_metrics.saturating_sub(1))) as usize;
        r.u16(hmtx + idx * 4).unwrap_or(0) as f32
    }

    /// Horizontal advance width of a glyph at `pixel_size` (em size in px).
    pub fn advance_px(&self, glyph: GlyphId, pixel_size: f32) -> f32 {
        self.advance(glyph) * pixel_size / self.units_per_em as f32
    }

    /// Left side bearing of a glyph, in font units.
    pub fn left_side_bearing(&self, glyph: GlyphId) -> f32 {
        let r = Reader::new(&self.data);
        let hmtx = self.table_offset(b"hmtx");
        if glyph < self.num_h_metrics {
            r.i16(hmtx + glyph as usize * 4 + 2).unwrap_or(0) as f32
        } else {
            let extra = (glyph - self.num_h_metrics) as usize;
            let base = hmtx + self.num_h_metrics as usize * 4;
            r.i16(base + extra * 2).unwrap_or(0) as f32
        }
    }

    /// Width of a string at `pixel_size`, summing glyph advances.
    /// (Kerning and complex-script shaping belong to the shaping layer.)
    pub fn measure(&self, text: &str, pixel_size: f32) -> f32 {
        let scale = pixel_size / self.units_per_em as f32;
        text.chars()
            .map(|c| self.advance(self.glyph_id(c)) * scale)
            .sum()
    }

    fn glyph_range(&self, glyph: GlyphId) -> Option<(usize, usize)> {
        if glyph >= self.num_glyphs {
            return None;
        }
        let r = Reader::new(&self.data);
        let loca = self.table_offset(b"loca");
        let glyf = self.table_offset(b"glyf");
        let (start, end) = if self.index_to_loc_format == 0 {
            (
                r.u16(loca + glyph as usize * 2).ok()? as usize * 2,
                r.u16(loca + (glyph as usize + 1) * 2).ok()? as usize * 2,
            )
        } else {
            (
                r.u32(loca + glyph as usize * 4).ok()? as usize,
                r.u32(loca + (glyph as usize + 1) * 4).ok()? as usize,
            )
        };
        if start >= end {
            return None; // empty glyph (e.g. space)
        }
        Some((glyf + start, glyf + end))
    }

    /// The outline of a glyph in font units (y up), resolving composites.
    /// Empty glyphs (space, unmapped) return an empty outline.
    pub fn outline(&self, glyph: GlyphId) -> Outline {
        if let Some(cff) = &self.cff {
            let (off, len) = self.tables[b"CFF "];
            return cff.outline(&self.data[off..off + len], glyph);
        }
        let mut outline = Outline::default();
        self.outline_into(glyph, 0, &mut outline);
        outline
    }

    /// True when outlines are CFF Type 2 charstrings (`.otf`,
    /// CID-keyed CJK faces) rather than TrueType `glyf`.
    pub fn is_cff(&self) -> bool {
        self.cff.is_some()
    }

    fn outline_into(&self, glyph: GlyphId, depth: u32, out: &mut Outline) {
        if depth > 8 {
            return; // guard against composite cycles in corrupt fonts
        }
        let Some((start, _end)) = self.glyph_range(glyph) else {
            return;
        };
        let r = Reader::new(&self.data);
        let Ok(num_contours) = r.i16(start) else {
            return;
        };
        if num_contours >= 0 {
            if let Some(contours) = parse_simple_glyph(&r, start, num_contours as usize) {
                out.contours.extend(contours);
            }
        } else {
            // Composite glyph: sequence of component records.
            let mut off = start + 10;
            loop {
                let (Ok(flags), Ok(component)) = (r.u16(off), r.u16(off + 2)) else {
                    return;
                };
                off += 4;
                let (arg1, arg2);
                if flags & 0x0001 != 0 {
                    // ARG_1_AND_2_ARE_WORDS
                    arg1 = r.i16(off).unwrap_or(0) as i32;
                    arg2 = r.i16(off + 2).unwrap_or(0) as i32;
                    off += 4;
                } else {
                    arg1 = r.i8(off).unwrap_or(0) as i32;
                    arg2 = r.i8(off + 1).unwrap_or(0) as i32;
                    off += 2;
                }
                // ARGS_ARE_XY_VALUES: args are offsets. Point-matching
                // (args are point indices) is rare; treat offset as zero.
                let (dx, dy) = if flags & 0x0002 != 0 {
                    (arg1 as f32, arg2 as f32)
                } else {
                    (0.0, 0.0)
                };
                let (mut xs, mut ys, mut s01, mut s10) = (1.0f32, 1.0f32, 0.0f32, 0.0f32);
                if flags & 0x0008 != 0 {
                    // WE_HAVE_A_SCALE
                    let s = r.f2dot14(off).unwrap_or(1.0);
                    xs = s;
                    ys = s;
                    off += 2;
                } else if flags & 0x0040 != 0 {
                    // WE_HAVE_AN_X_AND_Y_SCALE
                    xs = r.f2dot14(off).unwrap_or(1.0);
                    ys = r.f2dot14(off + 2).unwrap_or(1.0);
                    off += 4;
                } else if flags & 0x0080 != 0 {
                    // WE_HAVE_A_TWO_BY_TWO
                    xs = r.f2dot14(off).unwrap_or(1.0);
                    s01 = r.f2dot14(off + 2).unwrap_or(0.0);
                    s10 = r.f2dot14(off + 4).unwrap_or(0.0);
                    ys = r.f2dot14(off + 6).unwrap_or(1.0);
                    off += 8;
                }

                let mut sub = Outline::default();
                self.outline_into(component, depth + 1, &mut sub);
                for contour in sub.contours {
                    let points = contour
                        .points
                        .into_iter()
                        .map(|p| Point {
                            x: p.x * xs + p.y * s01 + dx,
                            y: p.x * s10 + p.y * ys + dy,
                            on_curve: p.on_curve,
                        })
                        .collect();
                    out.contours.push(Contour { points });
                }

                if flags & 0x0020 == 0 {
                    break; // no MORE_COMPONENTS
                }
            }
        }
    }
}

fn parse_simple_glyph(r: &Reader, start: usize, num_contours: usize) -> Option<Vec<Contour>> {
    if num_contours == 0 {
        return Some(Vec::new());
    }
    let mut off = start + 10;
    let mut end_points = Vec::with_capacity(num_contours);
    for _ in 0..num_contours {
        end_points.push(r.u16(off).ok()? as usize);
        off += 2;
    }
    let total_points = end_points.last().copied()? + 1;
    let instruction_len = r.u16(off).ok()? as usize;
    off += 2 + instruction_len;

    // Flags, with repeat expansion.
    let mut flags = Vec::with_capacity(total_points);
    while flags.len() < total_points {
        let flag = r.u8(off).ok()?;
        off += 1;
        flags.push(flag);
        if flag & 0x08 != 0 {
            let repeat = r.u8(off).ok()? as usize;
            off += 1;
            for _ in 0..repeat {
                flags.push(flag);
            }
        }
    }
    flags.truncate(total_points);

    // X coordinates (delta encoded).
    let mut xs = Vec::with_capacity(total_points);
    let mut x: i32 = 0;
    for &flag in &flags {
        if flag & 0x02 != 0 {
            let dx = r.u8(off).ok()? as i32;
            off += 1;
            x += if flag & 0x10 != 0 { dx } else { -dx };
        } else if flag & 0x10 == 0 {
            x += r.i16(off).ok()? as i32;
            off += 2;
        }
        xs.push(x);
    }
    // Y coordinates.
    let mut ys = Vec::with_capacity(total_points);
    let mut y: i32 = 0;
    for &flag in &flags {
        if flag & 0x04 != 0 {
            let dy = r.u8(off).ok()? as i32;
            off += 1;
            y += if flag & 0x20 != 0 { dy } else { -dy };
        } else if flag & 0x20 == 0 {
            y += r.i16(off).ok()? as i32;
            off += 2;
        }
        ys.push(y);
    }

    let mut contours = Vec::with_capacity(num_contours);
    let mut first = 0usize;
    for &last in &end_points {
        let points = (first..=last)
            .map(|i| Point {
                x: xs[i] as f32,
                y: ys[i] as f32,
                on_curve: flags[i] & 0x01 != 0,
            })
            .collect();
        contours.push(Contour { points });
        first = last + 1;
    }
    Some(contours)
}

/// Pick the best cmap subtable: prefer format 12 (full Unicode), then
/// format 4 (BMP). Returns (absolute offset, format).
fn choose_cmap(r: &Reader, cmap: usize) -> Result<(usize, u16)> {
    let num = r.u16(cmap + 2)? as usize;
    let mut best: Option<(u32, usize, u16)> = None; // (score, offset, format)
    for i in 0..num {
        let rec = cmap + 4 + i * 8;
        let platform = r.u16(rec)?;
        let encoding = r.u16(rec + 2)?;
        let offset = cmap + r.u32(rec + 4)? as usize;
        let format = r.u16(offset)?;
        if format != 4 && format != 12 {
            continue;
        }
        // Score: Unicode platform/encodings and format 12 preferred.
        let mut score = 0u32;
        if platform == 3 && encoding == 10 {
            score += 40;
        } else if platform == 0 {
            score += 30;
        } else if platform == 3 && encoding == 1 {
            score += 20;
        }
        if format == 12 {
            score += 10;
        }
        if best.map_or(true, |(s, _, _)| score > s) {
            best = Some((score, offset, format));
        }
    }
    best.map(|(_, off, fmt)| (off, fmt))
        .ok_or(FontError::Malformed("no format 4 or 12 cmap subtable"))
}

fn cmap_format4(r: &Reader, sub: usize, cp: u32) -> Option<GlyphId> {
    if cp > 0xFFFF {
        return None;
    }
    let cp = cp as u16;
    let seg_count = (r.u16(sub + 6).ok()? / 2) as usize;
    let end_codes = sub + 14;
    let start_codes = end_codes + 2 * seg_count + 2;
    let id_deltas = start_codes + 2 * seg_count;
    let id_range_offsets = id_deltas + 2 * seg_count;

    for seg in 0..seg_count {
        let end = r.u16(end_codes + seg * 2).ok()?;
        if cp > end {
            continue;
        }
        let start = r.u16(start_codes + seg * 2).ok()?;
        if cp < start {
            return None;
        }
        let delta = r.i16(id_deltas + seg * 2).ok()?;
        let range_offset = r.u16(id_range_offsets + seg * 2).ok()?;
        if range_offset == 0 {
            return Some(cp.wrapping_add(delta as u16));
        }
        let glyph_index_addr =
            id_range_offsets + seg * 2 + range_offset as usize + (cp - start) as usize * 2;
        let gid = r.u16(glyph_index_addr).ok()?;
        if gid == 0 {
            return None;
        }
        return Some(gid.wrapping_add(delta as u16));
    }
    None
}

fn cmap_format12(r: &Reader, sub: usize, cp: u32) -> Option<GlyphId> {
    let num_groups = r.u32(sub + 12).ok()? as usize;
    let groups = sub + 16;
    // Binary search over groups sorted by start code point.
    let (mut lo, mut hi) = (0usize, num_groups);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let rec = groups + mid * 12;
        let start = r.u32(rec).ok()?;
        let end = r.u32(rec + 4).ok()?;
        if cp < start {
            hi = mid;
        } else if cp > end {
            lo = mid + 1;
        } else {
            let base = r.u32(rec + 8).ok()?;
            return Some((base + (cp - start)) as GlyphId);
        }
    }
    None
}

#[cfg(test)]
pub(crate) mod ttc_tests {
    use super::*;

    /// One face of a synthetic collection for tests.
    pub(crate) enum FaceSpec<'a> {
        /// A whole plain font embedded in the collection, its table
        /// record offsets relocated to absolute file offsets.
        Embed(&'a [u8]),
        /// Raw bytes at the face offset (e.g. an `OTTO` CFF stub).
        Raw(&'a [u8]),
        /// A second directory whose records point at the tables of
        /// face N — how real collections share tables between faces.
        SharedDir(usize),
    }

    fn num_tables(font: &[u8]) -> usize {
        u16::from_be_bytes([font[4], font[5]]) as usize
    }

    /// Build a `ttcf` v1.0 collection from face specs.
    pub(crate) fn build_ttc(specs: &[FaceSpec]) -> Vec<u8> {
        let header = 12 + 4 * specs.len();
        let mut offsets = Vec::with_capacity(specs.len());
        let mut cursor = header;
        for spec in specs {
            cursor = (cursor + 3) & !3;
            offsets.push(cursor);
            cursor += match spec {
                FaceSpec::Embed(font) | FaceSpec::Raw(font) => font.len(),
                FaceSpec::SharedDir(of) => match &specs[*of] {
                    FaceSpec::Embed(font) => 12 + 16 * num_tables(font),
                    _ => panic!("SharedDir target must be Embed"),
                },
            };
        }
        let mut out = vec![0u8; cursor];
        out[..4].copy_from_slice(b"ttcf");
        out[4..6].copy_from_slice(&1u16.to_be_bytes()); // major
        out[8..12].copy_from_slice(&(specs.len() as u32).to_be_bytes());
        for (i, &offset) in offsets.iter().enumerate() {
            out[12 + 4 * i..16 + 4 * i].copy_from_slice(&(offset as u32).to_be_bytes());
        }
        for (spec, &offset) in specs.iter().zip(&offsets) {
            match spec {
                FaceSpec::Embed(font) => {
                    out[offset..offset + font.len()].copy_from_slice(font);
                    // Relocate table offsets to absolute file offsets.
                    for t in 0..num_tables(font) {
                        let field = offset + 12 + 16 * t + 8;
                        let rel = u32::from_be_bytes(out[field..field + 4].try_into().unwrap());
                        out[field..field + 4].copy_from_slice(&(rel + offset as u32).to_be_bytes());
                    }
                }
                FaceSpec::Raw(bytes) => {
                    out[offset..offset + bytes.len()].copy_from_slice(bytes);
                }
                FaceSpec::SharedDir(of) => {
                    let src = offsets[*of];
                    let len = 12
                        + 16 * num_tables(match &specs[*of] {
                            FaceSpec::Embed(font) => font,
                            _ => unreachable!(),
                        });
                    let dir: Vec<u8> = out[src..src + len].to_vec();
                    out[offset..offset + len].copy_from_slice(&dir);
                }
            }
        }
        out
    }

    pub(crate) fn dejavu_pair() -> Option<(Vec<u8>, Vec<u8>)> {
        let regular = std::fs::read("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf").ok()?;
        let bold = std::fs::read("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf").ok()?;
        Some((regular, bold))
    }

    #[test]
    fn unpacks_collection_faces() {
        let Some((regular, bold)) = dejavu_pair() else {
            return;
        };
        let otto = *b"OTTO\0\0\0\0\0\0\0\0\0\0\0\0";
        let ttc = build_ttc(&[
            FaceSpec::Embed(&regular),
            FaceSpec::Embed(&bold),
            FaceSpec::SharedDir(0),
            FaceSpec::Raw(&otto),
        ]);
        assert_eq!(Font::face_count(&ttc).unwrap(), 4);

        // load() takes the first loadable face.
        let first = Font::load(ttc.clone()).unwrap();
        assert_eq!(first.face_index(), 0);
        assert_eq!(first.family_name().as_deref(), Some("DejaVu Sans"));
        assert!(!first.outline(first.glyph_id('A')).is_empty());

        // Explicit faces keep their own name tables / glyphs.
        let bold_face = Font::load_face(ttc.clone(), 1).unwrap();
        assert_eq!(bold_face.face_index(), 1);
        assert!(
            bold_face.full_name().unwrap_or_default().contains("Bold"),
            "bold face full name: {:?}",
            bold_face.full_name()
        );
        assert!(bold_face.has_glyph('\u{4E2D}') == first.has_glyph('\u{4E2D}'));

        // Shared-directory face resolves through face 0's tables.
        let shared = Font::load_face(ttc.clone(), 2).unwrap();
        assert_eq!(shared.glyph_id('A'), first.glyph_id('A'));
        assert_eq!(
            shared.outline(shared.glyph_id('A')),
            first.outline(first.glyph_id('A'))
        );

        // The bare OTTO stub (no tables) errors strictly;
        // out-of-range errors too.
        assert!(Font::load_face(ttc.clone(), 3).is_err());
        assert!(Font::load_face(ttc.clone(), 4).is_err());

        // load_faces skips the stub face, keeps indices.
        let faces = Font::load_faces(ttc);
        assert_eq!(
            faces.iter().map(|f| f.face_index()).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        // Faces share one copy of the collection bytes.
        assert!(Arc::ptr_eq(&faces[0].data, &faces[1].data));
    }

    #[test]
    fn load_skips_leading_broken_face() {
        let Some((regular, _)) = dejavu_pair() else {
            return;
        };
        let otto = *b"OTTO\0\0\0\0\0\0\0\0\0\0\0\0";
        let ttc = build_ttc(&[FaceSpec::Raw(&otto), FaceSpec::Embed(&regular)]);
        let font = Font::load(ttc).unwrap();
        assert_eq!(font.face_index(), 1);
        assert_eq!(font.family_name().as_deref(), Some("DejaVu Sans"));
    }

    #[test]
    fn plain_font_is_one_face() {
        let Some((regular, _)) = dejavu_pair() else {
            return;
        };
        assert_eq!(Font::face_count(&regular).unwrap(), 1);
        assert_eq!(Font::load_face(regular.clone(), 0).unwrap().face_index(), 0);
        assert!(Font::load_face(regular.clone(), 1).is_err());
        assert_eq!(Font::load_faces(regular).len(), 1);
    }

    #[test]
    fn rejects_malformed_collections() {
        // Zero faces, implausible count, bad version, truncated
        // offset array, offset past EOF: all error, none panic.
        let mut zero = b"ttcf".to_vec();
        zero.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
        assert!(Font::load(zero).is_err());

        let mut huge = b"ttcf".to_vec();
        huge.extend_from_slice(&[0, 1, 0, 0]);
        huge.extend_from_slice(&u32::MAX.to_be_bytes());
        assert!(Font::face_count(&huge).is_err());

        let mut bad_version = b"ttcf".to_vec();
        bad_version.extend_from_slice(&[0, 9, 0, 0, 0, 0, 0, 1, 0, 0, 0, 16]);
        bad_version.extend_from_slice(&[0; 16]);
        assert!(Font::load(bad_version).is_err());

        let mut truncated = b"ttcf".to_vec();
        truncated.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 2, 0, 0, 0, 20]);
        assert!(Font::load(truncated).is_err());

        let mut past_eof = b"ttcf".to_vec();
        past_eof.extend_from_slice(&[0, 2, 0, 0, 0, 0, 0, 1]);
        past_eof.extend_from_slice(&9999u32.to_be_bytes());
        assert!(Font::load(past_eof.clone()).is_err());
        assert!(Font::load_faces(past_eof).is_empty());
    }

    #[test]
    fn real_cjk_collection_faces_render_via_cff() {
        // Linux Noto CJK ships CID-keyed CFF faces in a .ttc: they
        // must load and produce real outlines (this is the font
        // Linux users actually have for CJK filenames).
        let path = "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc";
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        assert!(Font::face_count(&bytes).unwrap() >= 5);
        let faces = Font::load_faces(bytes.clone());
        assert!(faces.len() >= 5, "faces loaded: {}", faces.len());
        assert!(faces.iter().all(|f| f.is_cff()));
        let font = Font::load(bytes).unwrap();
        assert!(font.is_cff());
        for ch in ['\u{4E2D}', '\u{6587}', '\u{3042}', '\u{D55C}'] {
            let gid = font.glyph_id(ch);
            assert_ne!(gid, 0, "{ch} unmapped");
            let outline = font.outline(gid);
            assert!(!outline.is_empty(), "{ch} outline empty");
            let (x0, y0, x1, y1) = outline.bounds().unwrap();
            assert!(x1 > x0 && y1 > y0, "{ch} bounds degenerate");
            let bitmap = font.rasterize(gid, 32.0);
            assert!(!bitmap.is_empty(), "{ch} raster empty");
            assert!(
                bitmap.data.iter().filter(|&&a| a > 0).count() > 50,
                "{ch} raster nearly blank"
            );
        }
        // Space stays empty; advance is full-width-ish.
        assert!(font.outline(font.glyph_id(' ')).is_empty());
        assert!(font.advance(font.glyph_id('\u{4E2D}')) > 0.0);
    }

    #[test]
    fn real_name_keyed_otf_renders_via_cff() {
        // URW Nimbus Sans is a name-keyed CFF .otf (no FDArray).
        let path = "/usr/share/fonts/opentype/urw-base35/NimbusSans-Regular.otf";
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let font = Font::load(bytes).unwrap();
        assert!(font.is_cff());
        for ch in ['A', 'g', 'R', '8'] {
            let gid = font.glyph_id(ch);
            assert_ne!(gid, 0, "{ch} unmapped");
            assert!(!font.outline(gid).is_empty(), "{ch} outline empty");
            assert!(!font.rasterize(gid, 32.0).is_empty(), "{ch} raster empty");
        }
        assert!(font.outline(font.glyph_id(' ')).is_empty());
    }
}
