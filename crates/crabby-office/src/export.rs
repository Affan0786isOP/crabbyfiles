//! OOXML writing: Writer documents as `.docx` and Sheets
//! workbooks as `.xlsx`, built from the same models
//! [`crate::import`] reads into. Packages are real OPC zip
//! files (content types, relationships, main part, styles,
//! numbering / shared strings) written with `crabby-core`'s
//! own `ZipWriter` — pure Rust, no new dependencies.
//!
//! Honest limits (no fidelity claim): only what the Crabby
//! models hold is written. There are no images, headers /
//! footers, footnotes, comments, hyperlinks, merged cells,
//! charts, conditional formatting, defined names or themes;
//! Slides has no `.pptx` writer yet (outline export only) and
//! there is no ODF (`.odt` / `.ods` / `.odp`) writing. Formula
//! text is written as typed in Sheets, so Crabby-only function
//! aliases (e.g. `AVG`) will show `#NAME?` in Excel until
//! edited; cached values are written alongside and
//! `fullCalcOnLoad` asks Excel to recalculate. Cells past the
//! Excel grid (column XFD / row 1048576) are dropped, and
//! characters XML 1.0 cannot represent are stripped.

use std::collections::HashMap;

use crabby_core::ZipWriter;

use crate::sheet::{CellAddr, CellFormat, CellValue, NumFmt, Sheet};
use crate::writer::{Align, Block, CharStyle, Document, ListKind, ParaStyle, Paragraph, Table};

const XML_DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const CT_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const OFFICE_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const CORE_PROPS_REL: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";

/// Escape text for XML character data, stripping characters
/// XML 1.0 cannot represent (controls other than tab / LF / CR,
/// and the non-characters U+FFFE / U+FFFF).
fn esc_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{fffe}' || c == '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

/// Escape text for a double-quoted XML attribute value.
fn esc_attr(s: &str) -> String {
    esc_text(s).replace('"', "&quot;")
}

fn core_props(title: &str) -> String {
    format!(
        "{XML_DECL}<cp:coreProperties \
         xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
         <dc:title>{}</dc:title><dc:creator>Crabby Office</dc:creator>\
         <cp:lastModifiedBy>Crabby Office</cp:lastModifiedBy></cp:coreProperties>",
        esc_text(title)
    )
}

fn content_types(overrides: &[(&str, &str)]) -> String {
    let mut out = format!(
        "{XML_DECL}<Types xmlns=\"{CT_NS}\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>"
    );
    for (part, ct) in overrides {
        out.push_str(&format!(
            "<Override PartName=\"{part}\" ContentType=\"{ct}\"/>"
        ));
    }
    out.push_str("</Types>");
    out
}

fn root_rels(main_part: &str, main_type: &str) -> String {
    format!(
        "{XML_DECL}<Relationships xmlns=\"{REL_NS}\">\
         <Relationship Id=\"rId1\" Type=\"{OFFICE_REL}/{main_type}\" Target=\"{main_part}\"/>\
         <Relationship Id=\"rId2\" Type=\"{CORE_PROPS_REL}\" Target=\"docProps/core.xml\"/>\
         </Relationships>"
    )
}

// ---------------- DOCX ----------------

fn style_id(style: ParaStyle) -> &'static str {
    match style {
        ParaStyle::Normal => "Normal",
        ParaStyle::Title => "Title",
        ParaStyle::Heading1 => "Heading1",
        ParaStyle::Heading2 => "Heading2",
        ParaStyle::Heading3 => "Heading3",
        ParaStyle::Quote => "Quote",
        ParaStyle::Caption => "Caption",
    }
}

fn on_off(tag: &str, on: bool) -> String {
    if on {
        format!("<w:{tag}/>")
    } else {
        format!("<w:{tag} w:val=\"false\"/>")
    }
}

/// Run properties in CT_RPr schema order. Bold / italic /
/// strike / underline / size are always explicit so a run
/// that differs from its paragraph style (e.g. non-bold text
/// in a heading) survives in Word and in our own importer,
/// which starts from the style defaults.
fn run_props(style: &CharStyle) -> String {
    let mut out = String::from("<w:rPr>");
    out.push_str(&on_off("b", style.bold));
    out.push_str(&on_off("i", style.italic));
    out.push_str(&on_off("strike", style.strike));
    if let Some(color) = style.color {
        out.push_str(&format!("<w:color w:val=\"{:06X}\"/>", color & 0xFF_FFFF));
    }
    let half_points = (style.size_pt.clamp(4.0, 96.0) * 2.0).round() as i64;
    out.push_str(&format!("<w:sz w:val=\"{half_points}\"/>"));
    out.push_str(if style.underline {
        "<w:u w:val=\"single\"/>"
    } else {
        "<w:u w:val=\"none\"/>"
    });
    out.push_str("</w:rPr>");
    out
}

/// One run's text, with tabs and line breaks as the Word
/// elements for them (a literal newline inside `w:t` would
/// collapse to a space in Word).
fn run_xml(text: &str, style: &CharStyle) -> String {
    let mut out = String::from("<w:r>");
    out.push_str(&run_props(style));
    let mut buf = String::new();
    let flush = |out: &mut String, buf: &mut String| {
        if !buf.is_empty() {
            out.push_str("<w:t xml:space=\"preserve\">");
            out.push_str(&esc_text(buf));
            out.push_str("</w:t>");
            buf.clear();
        }
    };
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\t' => {
                flush(&mut out, &mut buf);
                out.push_str("<w:tab/>");
            }
            '\n' | '\r' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                flush(&mut out, &mut buf);
                out.push_str("<w:br/>");
            }
            _ => buf.push(c),
        }
    }
    flush(&mut out, &mut buf);
    out.push_str("</w:r>");
    out
}

fn paragraph_xml(para: &Paragraph, num_id: Option<u32>) -> String {
    let mut out = String::from("<w:p><w:pPr>");
    if para.style != ParaStyle::Normal {
        out.push_str(&format!("<w:pStyle w:val=\"{}\"/>", style_id(para.style)));
    }
    if let Some(num_id) = num_id {
        out.push_str(&format!(
            "<w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{num_id}\"/></w:numPr>",
            para.level.min(4)
        ));
    }
    let after = (para.space_after_pt.clamp(0.0, 72.0) * 20.0).round() as i64;
    out.push_str(&format!(
        "<w:spacing w:after=\"{after}\" w:line=\"276\" w:lineRule=\"auto\"/>"
    ));
    let jc = match para.align {
        Align::Left => None,
        Align::Center => Some("center"),
        Align::Right => Some("right"),
        Align::Justify => Some("both"),
    };
    if let Some(jc) = jc {
        out.push_str(&format!("<w:jc w:val=\"{jc}\"/>"));
    }
    out.push_str("</w:pPr>");
    for run in &para.runs {
        if !run.text.is_empty() {
            out.push_str(&run_xml(&run.text, &run.style));
        }
    }
    out.push_str("</w:p>");
    out
}

fn table_xml(table: &Table) -> String {
    let cols = table.cols().max(1);
    // Column weights -> twips across a 6.5in text width.
    let total: f32 = (0..cols)
        .map(|c| table.col_weights.get(c).copied().unwrap_or(1.0).max(0.05))
        .sum();
    let widths: Vec<i64> = (0..cols)
        .map(|c| {
            let w = table.col_weights.get(c).copied().unwrap_or(1.0).max(0.05);
            ((w / total) * 9360.0).round().max(120.0) as i64
        })
        .collect();
    let borders = ["top", "left", "bottom", "right", "insideH", "insideV"]
        .iter()
        .map(|edge| {
            format!("<w:{edge} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"B0B7C3\"/>")
        })
        .collect::<String>();
    let mut out = format!(
        "<w:tbl><w:tblPr><w:tblW w:w=\"0\" w:type=\"auto\"/>\
         <w:tblBorders>{borders}</w:tblBorders></w:tblPr><w:tblGrid>"
    );
    for w in &widths {
        out.push_str(&format!("<w:gridCol w:w=\"{w}\"/>"));
    }
    out.push_str("</w:tblGrid>");
    let rows: Vec<&Vec<String>> = if table.cells.is_empty() {
        Vec::new()
    } else {
        table.cells.iter().collect()
    };
    for (ri, row) in rows.iter().enumerate() {
        out.push_str("<w:tr>");
        if ri == 0 && table.header_row {
            out.push_str("<w:trPr><w:tblHeader/></w:trPr>");
        }
        for c in 0..cols {
            let text = row.get(c).map(|s| s.as_str()).unwrap_or("");
            out.push_str(&format!(
                "<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/></w:tcPr>",
                widths[c]
            ));
            // Cell text is plain in the model; newlines become
            // separate cell paragraphs, header cells are bold.
            let style = CharStyle {
                bold: ri == 0 && table.header_row,
                ..Default::default()
            };
            for line in text.split('\n') {
                out.push_str("<w:p>");
                if !line.is_empty() {
                    out.push_str(&run_xml(line, &style));
                }
                out.push_str("</w:p>");
            }
            out.push_str("</w:tc>");
        }
        out.push_str("</w:tr>");
    }
    if rows.is_empty() {
        out.push_str("<w:tr><w:tc><w:p/></w:tc></w:tr>");
    }
    out.push_str("</w:tbl>");
    out
}

/// Numbering definitions: abstract 0 = bullets, abstract 1 =
/// decimal. Each contiguous numbered run in the document gets
/// its own `w:num` (ids from 2 up; 1 is the shared bullet
/// list) so numbering restarts where the model restarts it
/// instead of continuing through the whole document.
fn numbering_xml(numbered_lists: u32) -> String {
    let mut out = format!(
        "{XML_DECL}<w:numbering \
         xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">"
    );
    for (abstract_id, fmt, text) in [(0, "bullet", "\u{2022}"), (1, "decimal", "%1.")] {
        out.push_str(&format!(
            "<w:abstractNum w:abstractNumId=\"{abstract_id}\">"
        ));
        out.push_str(if abstract_id == 0 {
            "<w:multiLevelType w:val=\"hybridMultilevel\"/>"
        } else {
            "<w:multiLevelType w:val=\"multilevel\"/>"
        });
        for level in 0..=4u32 {
            let left = 720 * (level + 1);
            out.push_str(&format!(
                "<w:lvl w:ilvl=\"{level}\"><w:start w:val=\"1\"/>\
                 <w:numFmt w:val=\"{fmt}\"/><w:lvlText w:val=\"{}\"/>\
                 <w:lvlJc w:val=\"left\"/>\
                 <w:pPr><w:ind w:left=\"{left}\" w:hanging=\"360\"/></w:pPr></w:lvl>",
                esc_attr(text)
            ));
        }
        out.push_str("</w:abstractNum>");
    }
    out.push_str("<w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>");
    for i in 0..numbered_lists {
        out.push_str(&format!(
            "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"1\"/></w:num>",
            i + 2
        ));
    }
    out.push_str("</w:numbering>");
    out
}

fn docx_styles_xml() -> String {
    // (styleId, display name, size pt, bold, italic, colour,
    // outline level, space before/after in twentieths of a pt)
    let styles: &[(
        &str,
        &str,
        f32,
        bool,
        bool,
        Option<&str>,
        Option<u32>,
        i64,
        i64,
    )] = &[
        ("Normal", "Normal", 11.0, false, false, None, None, 0, 120),
        (
            "Title",
            "Title",
            26.0,
            true,
            false,
            Some("1F3864"),
            None,
            0,
            160,
        ),
        (
            "Heading1",
            "heading 1",
            17.0,
            true,
            false,
            Some("1F3864"),
            Some(0),
            360,
            120,
        ),
        (
            "Heading2",
            "heading 2",
            14.0,
            true,
            false,
            Some("2E5496"),
            Some(1),
            280,
            100,
        ),
        (
            "Heading3",
            "heading 3",
            12.0,
            true,
            false,
            Some("2E5496"),
            Some(2),
            240,
            80,
        ),
        (
            "Quote",
            "Quote",
            11.0,
            false,
            true,
            Some("404040"),
            None,
            120,
            120,
        ),
        (
            "Caption",
            "Caption",
            9.5,
            false,
            true,
            Some("595959"),
            None,
            60,
            120,
        ),
    ];
    let mut out = format!(
        "{XML_DECL}<w:styles \
         xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
         <w:docDefaults><w:rPrDefault><w:rPr>\
         <w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\"/>\
         <w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/></w:rPr></w:rPrDefault>\
         <w:pPrDefault><w:pPr><w:spacing w:after=\"120\" w:line=\"276\" \
         w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>"
    );
    for (id, name, size, bold, italic, color, outline, before, after) in styles {
        let default = if *id == "Normal" {
            " w:default=\"1\""
        } else {
            ""
        };
        out.push_str(&format!(
            "<w:style w:type=\"paragraph\" w:styleId=\"{id}\"{default}>\
             <w:name w:val=\"{name}\"/>"
        ));
        if *id != "Normal" {
            out.push_str("<w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/>");
        }
        out.push_str("<w:qFormat/><w:pPr>");
        if outline.is_some() || id.starts_with("Heading") || *id == "Title" {
            out.push_str("<w:keepNext/>");
        }
        out.push_str(&format!(
            "<w:spacing w:before=\"{before}\" w:after=\"{after}\"/>"
        ));
        if let Some(level) = outline {
            out.push_str(&format!("<w:outlineLvl w:val=\"{level}\"/>"));
        }
        out.push_str("</w:pPr><w:rPr>");
        if *bold {
            out.push_str("<w:b/>");
        }
        if *italic {
            out.push_str("<w:i/>");
        }
        if let Some(color) = color {
            out.push_str(&format!("<w:color w:val=\"{color}\"/>"));
        }
        let half = (size * 2.0).round() as i64;
        out.push_str(&format!(
            "<w:sz w:val=\"{half}\"/><w:szCs w:val=\"{half}\"/>"
        ));
        out.push_str("</w:rPr></w:style>");
    }
    out.push_str("</w:styles>");
    out
}

/// Export a Writer document as `.docx` bytes.
pub fn export_docx(doc: &Document) -> Vec<u8> {
    // Assign numbering ids: bullets share numId 1; each
    // contiguous numbered run gets a fresh numId so it
    // restarts at 1.
    let mut num_ids: Vec<Option<u32>> = Vec::with_capacity(doc.blocks.len());
    let mut numbered_lists = 0u32;
    let mut in_numbered = false;
    for block in &doc.blocks {
        match block {
            Block::Para(p) if p.list == ListKind::Bullet => {
                num_ids.push(Some(1));
                in_numbered = false;
            }
            Block::Para(p) if p.list == ListKind::Numbered => {
                if !in_numbered {
                    numbered_lists += 1;
                    in_numbered = true;
                }
                num_ids.push(Some(numbered_lists + 1));
            }
            _ => {
                num_ids.push(None);
                in_numbered = false;
            }
        }
    }

    let mut body = String::new();
    if doc.blocks.is_empty() {
        body.push_str("<w:p/>");
    }
    for (block, num_id) in doc.blocks.iter().zip(&num_ids) {
        match block {
            Block::Para(p) => body.push_str(&paragraph_xml(p, *num_id)),
            Block::Table(t) => body.push_str(&table_xml(t)),
        }
    }
    let document = format!(
        "{XML_DECL}<w:document \
         xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
         xmlns:r=\"{OFFICE_REL}\"><w:body>{body}\
         <w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/>\
         <w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" \
         w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr>\
         </w:body></w:document>"
    );
    let doc_rels = format!(
        "{XML_DECL}<Relationships xmlns=\"{REL_NS}\">\
         <Relationship Id=\"rId1\" Type=\"{OFFICE_REL}/styles\" Target=\"styles.xml\"/>\
         <Relationship Id=\"rId2\" Type=\"{OFFICE_REL}/numbering\" Target=\"numbering.xml\"/>\
         </Relationships>"
    );
    let types = content_types(&[
        (
            "/word/document.xml",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
        ),
        (
            "/word/styles.xml",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml",
        ),
        (
            "/word/numbering.xml",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml",
        ),
        (
            "/docProps/core.xml",
            "application/vnd.openxmlformats-package.core-properties+xml",
        ),
    ]);
    let mut zip = ZipWriter::new();
    zip.add_file("[Content_Types].xml", types.as_bytes(), true);
    zip.add_file(
        "_rels/.rels",
        root_rels("word/document.xml", "officeDocument").as_bytes(),
        true,
    );
    zip.add_file("word/document.xml", document.as_bytes(), true);
    zip.add_file("word/_rels/document.xml.rels", doc_rels.as_bytes(), true);
    zip.add_file("word/styles.xml", docx_styles_xml().as_bytes(), true);
    zip.add_file(
        "word/numbering.xml",
        numbering_xml(numbered_lists).as_bytes(),
        true,
    );
    zip.add_file("docProps/core.xml", core_props(&doc.title).as_bytes(), true);
    zip.finish()
}

// ---------------- XLSX ----------------

/// Excel sheet names: at most 31 chars, none of `[]:*?/\`,
/// not blank, unique case-insensitively within the workbook.
fn sheet_names(sheets: &[Sheet]) -> Vec<String> {
    let mut used: Vec<String> = Vec::new();
    let mut names = Vec::with_capacity(sheets.len());
    for (i, sheet) in sheets.iter().enumerate() {
        let cleaned: String = sheet
            .name
            .chars()
            .map(|c| {
                if matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\') || (c as u32) < 0x20 {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let mut base: String = cleaned.trim().chars().take(31).collect();
        if base.is_empty() {
            base = format!("Sheet{}", i + 1);
        }
        let mut name = base.clone();
        let mut n = 2;
        while used.iter().any(|u| u.eq_ignore_ascii_case(&name)) {
            let suffix = format!(" ({n})");
            let keep = 31usize.saturating_sub(suffix.chars().count());
            name = format!("{}{suffix}", base.chars().take(keep).collect::<String>());
            n += 1;
        }
        used.push(name.clone());
        names.push(name);
    }
    names
}

fn num_fmt_id(fmt: NumFmt) -> u32 {
    // ECMA-376 built-in ids; the importer maps them back.
    match fmt {
        NumFmt::General => 0,
        NumFmt::Fixed2 => 2,    // 0.00
        NumFmt::Thousands => 3, // #,##0
        NumFmt::Percent => 10,  // 0.00%
        NumFmt::Currency => 44, // accounting _("$"* #,##0.00_)
    }
}

/// Deduplicated style tables for `xl/styles.xml`.
#[derive(Default)]
struct XlsxStyles {
    fonts: Vec<(bool, bool, Option<u32>)>,
    fills: Vec<Option<u32>>,
    xfs: Vec<(u32, usize, usize, bool)>, // numFmtId, fontId, fillId, align_right
}

impl XlsxStyles {
    fn new() -> Self {
        // Fills 0 and 1 are reserved (none / gray125).
        Self {
            fonts: vec![(false, false, None)],
            fills: vec![None, None],
            xfs: vec![(0, 0, 0, false)],
        }
    }

    fn xf_index(&mut self, format: &CellFormat) -> usize {
        let font = (format.bold, format.italic, format.ink);
        let font_id = match self.fonts.iter().position(|f| *f == font) {
            Some(i) => i,
            None => {
                self.fonts.push(font);
                self.fonts.len() - 1
            }
        };
        let fill_id = match format.fill {
            None => 0,
            Some(color) => match self.fills.iter().position(|f| *f == Some(color)) {
                Some(i) => i,
                None => {
                    self.fills.push(Some(color));
                    self.fills.len() - 1
                }
            },
        };
        let xf = (
            num_fmt_id(format.num_fmt),
            font_id,
            fill_id,
            format.align_right,
        );
        match self.xfs.iter().position(|x| *x == xf) {
            Some(i) => i,
            None => {
                self.xfs.push(xf);
                self.xfs.len() - 1
            }
        }
    }

    fn xml(&self) -> String {
        let mut out = format!(
            "{XML_DECL}<styleSheet \
             xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">"
        );
        out.push_str(&format!("<fonts count=\"{}\">", self.fonts.len()));
        for (bold, italic, ink) in &self.fonts {
            out.push_str("<font>");
            if *bold {
                out.push_str("<b/>");
            }
            if *italic {
                out.push_str("<i/>");
            }
            out.push_str("<sz val=\"11\"/>");
            match ink {
                Some(color) => {
                    out.push_str(&format!("<color rgb=\"FF{:06X}\"/>", color & 0xFF_FFFF))
                }
                None => out.push_str("<color theme=\"1\"/>"),
            }
            out.push_str("<name val=\"Calibri\"/><family val=\"2\"/></font>");
        }
        out.push_str("</fonts>");
        out.push_str(&format!("<fills count=\"{}\">", self.fills.len()));
        out.push_str("<fill><patternFill patternType=\"none\"/></fill>");
        out.push_str("<fill><patternFill patternType=\"gray125\"/></fill>");
        for fill in self.fills.iter().skip(2) {
            let rgb = format!("FF{:06X}", fill.unwrap_or(0) & 0xFF_FFFF);
            out.push_str(&format!(
                "<fill><patternFill patternType=\"solid\">\
                 <fgColor rgb=\"{rgb}\"/><bgColor rgb=\"{rgb}\"/>\
                 </patternFill></fill>"
            ));
        }
        out.push_str("</fills>");
        out.push_str("<borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>");
        out.push_str(
            "<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>",
        );
        out.push_str(&format!("<cellXfs count=\"{}\">", self.xfs.len()));
        for (num_fmt, font_id, fill_id, align_right) in &self.xfs {
            out.push_str(&format!(
                "<xf numFmtId=\"{num_fmt}\" fontId=\"{font_id}\" fillId=\"{fill_id}\" \
                 borderId=\"0\" xfId=\"0\""
            ));
            if *num_fmt != 0 {
                out.push_str(" applyNumberFormat=\"1\"");
            }
            if *font_id != 0 {
                out.push_str(" applyFont=\"1\"");
            }
            if *fill_id != 0 {
                out.push_str(" applyFill=\"1\"");
            }
            if *align_right {
                out.push_str(" applyAlignment=\"1\"><alignment horizontal=\"right\"/></xf>");
            } else {
                out.push_str("/>");
            }
        }
        out.push_str("</cellXfs>");
        out.push_str(
            "<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>",
        );
        out.push_str("</styleSheet>");
        out
    }
}

/// Cached `<v>` payload for a value: (t attribute, v text).
/// `None` means no value element (empty cell / empty result).
fn cached_value(
    value: &CellValue,
    shared: &mut SharedStrings,
) -> Option<(Option<&'static str>, String)> {
    match value {
        CellValue::Empty => None,
        CellValue::Number(n) if n.is_finite() => Some((None, format!("{n:?}"))),
        CellValue::Number(_) => Some((Some("e"), "#NUM!".into())),
        CellValue::Bool(b) => Some((Some("b"), if *b { "1" } else { "0" }.into())),
        CellValue::Text(s) => Some((Some("s"), shared.intern(s).to_string())),
        CellValue::Error(e) => {
            // Only Excel's own error codes are valid cached
            // values; Crabby-only codes (#CYCLE!) map to
            // #VALUE! in the cache (the formula, if any, is
            // preserved and recalculated on load).
            let code = match e.as_str() {
                "#DIV/0!" | "#VALUE!" | "#REF!" | "#NAME?" | "#NUM!" | "#N/A" | "#NULL!" => {
                    e.as_str()
                }
                _ => "#VALUE!",
            };
            Some((Some("e"), code.into()))
        }
    }
}

#[derive(Default)]
struct SharedStrings {
    map: HashMap<String, usize>,
    list: Vec<String>,
    total: usize,
}

impl SharedStrings {
    fn intern(&mut self, s: &str) -> usize {
        self.total += 1;
        if let Some(i) = self.map.get(s) {
            return *i;
        }
        let i = self.list.len();
        self.map.insert(s.to_string(), i);
        self.list.push(s.to_string());
        i
    }

    fn xml(&self) -> String {
        let mut out = format!(
            "{XML_DECL}<sst \
             xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
             count=\"{}\" uniqueCount=\"{}\">",
            self.total,
            self.list.len()
        );
        for s in &self.list {
            out.push_str("<si><t xml:space=\"preserve\">");
            out.push_str(&esc_text(s));
            out.push_str("</t></si>");
        }
        out.push_str("</sst>");
        out
    }
}

fn worksheet_xml(sheet: &Sheet, styles: &mut XlsxStyles, shared: &mut SharedStrings) -> String {
    // Recalculate a clone so cached values are present even
    // for cells inserted directly into the public map.
    let mut sheet = sheet.clone();
    sheet.recalc();

    let mut cells: Vec<(CellAddr, &crate::sheet::Cell)> = sheet
        .cells
        .iter()
        .filter(|(addr, _)| addr.col <= 16_383 && addr.row <= 1_048_575)
        .map(|(addr, cell)| (*addr, cell))
        .collect();
    cells.sort_by_key(|(addr, _)| (addr.row, addr.col));

    let mut out = format!(
        "{XML_DECL}<worksheet \
         xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
         xmlns:r=\"{OFFICE_REL}\">"
    );
    if let (Some(first), Some(last)) = (cells.first(), cells.last()) {
        let min_col = cells.iter().map(|(a, _)| a.col).min().unwrap_or(0);
        let max_col = cells.iter().map(|(a, _)| a.col).max().unwrap_or(0);
        out.push_str(&format!(
            "<dimension ref=\"{}:{}\"/>",
            CellAddr::new(min_col, first.0.row).name(),
            CellAddr::new(max_col, last.0.row).name()
        ));
    }
    out.push_str("<sheetViews><sheetView workbookViewId=\"0\"/></sheetViews>");
    out.push_str("<sheetFormatPr defaultRowHeight=\"15\"/>");
    if !sheet.col_widths.is_empty() {
        out.push_str("<cols>");
        for (col, px) in &sheet.col_widths {
            if *col > 16_383 {
                continue;
            }
            // Inverse of the importer's px = width * 7 + 5.
            let width = ((px - 5.0) / 7.0).clamp(2.0, 80.0);
            out.push_str(&format!(
                "<col min=\"{}\" max=\"{}\" width=\"{width:.2}\" customWidth=\"1\"/>",
                col + 1,
                col + 1
            ));
        }
        out.push_str("</cols>");
    }
    out.push_str("<sheetData>");
    let mut current_row: Option<u32> = None;
    for (addr, cell) in &cells {
        if current_row != Some(addr.row) {
            if current_row.is_some() {
                out.push_str("</row>");
            }
            out.push_str(&format!("<row r=\"{}\">", addr.row + 1));
            current_row = Some(addr.row);
        }
        let xf = styles.xf_index(&cell.format);
        let value = sheet.value(*addr);
        if cell.is_formula() {
            // Formula text as typed (without the leading =),
            // plus the cached result. A text result is t="str"
            // with the literal string, not a shared string.
            let (t, v) = match &value {
                CellValue::Text(s) => (Some("str"), Some(esc_text(s))),
                other => match cached_value(other, shared) {
                    Some((t, v)) => (t, Some(v)),
                    None => (None, None),
                },
            };
            out.push_str(&format!("<c r=\"{}\" s=\"{xf}\"", addr.name()));
            if let Some(t) = t {
                out.push_str(&format!(" t=\"{t}\""));
            }
            out.push_str(&format!("><f>{}</f>", esc_text(cell.input[1..].trim())));
            if let Some(v) = v {
                out.push_str(&format!("<v>{v}</v>"));
            }
            out.push_str("</c>");
        } else {
            match cached_value(&value, shared) {
                Some((t, v)) => {
                    out.push_str(&format!("<c r=\"{}\" s=\"{xf}\"", addr.name()));
                    if let Some(t) = t {
                        out.push_str(&format!(" t=\"{t}\""));
                    }
                    out.push_str(&format!("><v>{v}</v></c>"));
                }
                None => {
                    // Style-only cell; skip entirely when it
                    // carries no formatting either.
                    if xf != 0 {
                        out.push_str(&format!("<c r=\"{}\" s=\"{xf}\"/>", addr.name()));
                    }
                }
            }
        }
    }
    if current_row.is_some() {
        out.push_str("</row>");
    }
    out.push_str("</sheetData></worksheet>");
    out
}

/// Export a workbook (one or more sheets) as `.xlsx` bytes.
/// `active` is the initially selected tab index.
pub fn export_xlsx(sheets: &[Sheet], active: usize) -> Vec<u8> {
    let fallback;
    let sheets: &[Sheet] = if sheets.is_empty() {
        fallback = [Sheet::new("Sheet1")];
        &fallback
    } else {
        sheets
    };
    let names = sheet_names(sheets);
    let active = active.min(sheets.len() - 1);

    let mut styles = XlsxStyles::new();
    let mut shared = SharedStrings::default();
    let sheet_parts: Vec<String> = sheets
        .iter()
        .map(|sheet| worksheet_xml(sheet, &mut styles, &mut shared))
        .collect();
    let has_shared = !shared.list.is_empty();

    let mut workbook = format!(
        "{XML_DECL}<workbook \
         xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
         xmlns:r=\"{OFFICE_REL}\">\
         <bookViews><workbookView activeTab=\"{active}\"/></bookViews><sheets>"
    );
    for (i, name) in names.iter().enumerate() {
        workbook.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"/>",
            esc_attr(name),
            i + 1,
            i + 1
        ));
    }
    workbook.push_str("</sheets><calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/></workbook>");

    let mut workbook_rels = format!("{XML_DECL}<Relationships xmlns=\"{REL_NS}\">");
    for i in 0..sheets.len() {
        workbook_rels.push_str(&format!(
            "<Relationship Id=\"rId{}\" Type=\"{OFFICE_REL}/worksheet\" \
             Target=\"worksheets/sheet{}.xml\"/>",
            i + 1,
            i + 1
        ));
    }
    let mut next_rid = sheets.len() + 1;
    workbook_rels.push_str(&format!(
        "<Relationship Id=\"rId{next_rid}\" Type=\"{OFFICE_REL}/styles\" Target=\"styles.xml\"/>"
    ));
    next_rid += 1;
    if has_shared {
        workbook_rels.push_str(&format!(
            "<Relationship Id=\"rId{next_rid}\" Type=\"{OFFICE_REL}/sharedStrings\" \
             Target=\"sharedStrings.xml\"/>"
        ));
    }
    workbook_rels.push_str("</Relationships>");

    let mut overrides: Vec<(String, &'static str)> = vec![(
        "/xl/workbook.xml".into(),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
    )];
    for i in 0..sheets.len() {
        overrides.push((
            format!("/xl/worksheets/sheet{}.xml", i + 1),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml",
        ));
    }
    overrides.push((
        "/xl/styles.xml".into(),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml",
    ));
    if has_shared {
        overrides.push((
            "/xl/sharedStrings.xml".into(),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml",
        ));
    }
    overrides.push((
        "/docProps/core.xml".into(),
        "application/vnd.openxmlformats-package.core-properties+xml",
    ));
    let override_refs: Vec<(&str, &str)> = overrides
        .iter()
        .map(|(part, ct)| (part.as_str(), *ct))
        .collect();

    let title = names.first().cloned().unwrap_or_default();
    let mut zip = ZipWriter::new();
    zip.add_file(
        "[Content_Types].xml",
        content_types(&override_refs).as_bytes(),
        true,
    );
    zip.add_file(
        "_rels/.rels",
        root_rels("xl/workbook.xml", "officeDocument").as_bytes(),
        true,
    );
    zip.add_file("xl/workbook.xml", workbook.as_bytes(), true);
    zip.add_file("xl/_rels/workbook.xml.rels", workbook_rels.as_bytes(), true);
    for (i, part) in sheet_parts.iter().enumerate() {
        zip.add_file(
            &format!("xl/worksheets/sheet{}.xml", i + 1),
            part.as_bytes(),
            true,
        );
    }
    zip.add_file("xl/styles.xml", styles.xml().as_bytes(), true);
    if has_shared {
        zip.add_file("xl/sharedStrings.xml", shared.xml().as_bytes(), true);
    }
    zip.add_file("docProps/core.xml", core_props(&title).as_bytes(), true);
    zip.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::{detect_kind, import_docx_bytes, import_xlsx_bytes, ImportKind};
    use crate::writer::{Run, Table};

    fn part(bytes: &[u8], name: &str) -> String {
        let entries = crabby_core::list_zip(bytes).expect("valid zip");
        let entry = entries
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("part {name} missing"));
        String::from_utf8(crabby_core::read_zip_entry(bytes, entry).expect("read part"))
            .expect("utf8 part")
    }

    fn part_names(bytes: &[u8]) -> Vec<String> {
        crabby_core::list_zip(bytes)
            .expect("valid zip")
            .iter()
            .map(|e| e.name.clone())
            .collect()
    }

    #[test]
    fn docx_round_trips_through_importer() {
        let mut doc = Document::new("Quarterly <Report> & Notes");
        doc.blocks = vec![
            Block::Para(Paragraph::styled("Quarterly Report", ParaStyle::Title)),
            Block::Para(Paragraph::from_runs(
                vec![
                    Run::new("Revenue grew "),
                    Run::bold("12%"),
                    Run::styled(
                        " — see notes.\tDetails\nsecond line",
                        CharStyle {
                            italic: true,
                            underline: true,
                            color: Some(0xC00000),
                            size_pt: 10.0,
                            ..Default::default()
                        },
                    ),
                ],
                ParaStyle::Normal,
            )),
            Block::Para(Paragraph::styled("Findings", ParaStyle::Heading1)),
            Block::Para({
                let mut p = Paragraph::new("First finding");
                p.list = ListKind::Bullet;
                p
            }),
            Block::Para({
                let mut p = Paragraph::new("Nested finding");
                p.list = ListKind::Bullet;
                p.level = 1;
                p
            }),
            Block::Para({
                let mut p = Paragraph::new("Step one");
                p.list = ListKind::Numbered;
                p
            }),
            Block::Para({
                let mut p = Paragraph::new("Step two");
                p.list = ListKind::Numbered;
                p
            }),
            Block::Para({
                let mut p = Paragraph::styled("Centered quote", ParaStyle::Quote);
                p.align = Align::Center;
                p.space_after_pt = 12.0;
                p
            }),
            Block::Table({
                let mut t = Table::new(2, 2);
                t.col_weights = vec![2.0, 1.0];
                t.set(0, 0, "Region");
                t.set(0, 1, "Sales");
                t.set(1, 0, "North\n(second line)");
                t.set(1, 1, "42");
                t
            }),
            Block::Para({
                let mut p = Paragraph::new("Restarted step");
                p.list = ListKind::Numbered;
                p
            }),
        ];

        let bytes = export_docx(&doc);
        assert_eq!(detect_kind(&bytes).unwrap(), ImportKind::Docx);
        assert_eq!(
            part_names(&bytes),
            [
                "[Content_Types].xml",
                "_rels/.rels",
                "word/document.xml",
                "word/_rels/document.xml.rels",
                "word/styles.xml",
                "word/numbering.xml",
                "docProps/core.xml",
            ]
        );
        let document = part(&bytes, "word/document.xml");
        assert!(document.contains("xml:space=\"preserve\""), "{document}");
        assert!(document.contains("<w:tab/>") && document.contains("<w:br/>"));
        // Two numbered runs -> two distinct numIds, both decimal.
        let numbering = part(&bytes, "word/numbering.xml");
        assert!(numbering.contains("w:numId=\"2\"") && numbering.contains("w:numId=\"3\""));

        let (back, report) = import_docx_bytes(&bytes).expect("reimport docx");
        assert_eq!(report.title.as_deref(), Some("Quarterly <Report> & Notes"));
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(back.blocks.len(), doc.blocks.len());

        let Block::Para(title) = &back.blocks[0] else {
            panic!("title block");
        };
        assert_eq!(title.style, ParaStyle::Title);
        assert_eq!(title.text(), "Quarterly Report");

        let Block::Para(body) = &back.blocks[1] else {
            panic!("body block");
        };
        assert_eq!(
            body.text(),
            "Revenue grew 12% — see notes.\tDetails\nsecond line"
        );
        assert!(body.runs.iter().any(|r| r.text == "12%" && r.style.bold));
        let styled = body.runs.last().unwrap();
        assert!(styled.style.italic && styled.style.underline);
        assert_eq!(styled.style.color, Some(0xC00000));
        assert_eq!(styled.style.size_pt, 10.0);

        let Block::Para(heading) = &back.blocks[2] else {
            panic!("heading block");
        };
        assert_eq!(heading.style, ParaStyle::Heading1);

        let lists: Vec<(ListKind, u8)> = back.blocks[3..7]
            .iter()
            .map(|b| match b {
                Block::Para(p) => (p.list, p.level),
                _ => panic!("list block"),
            })
            .collect();
        assert_eq!(
            lists,
            [
                (ListKind::Bullet, 0),
                (ListKind::Bullet, 1),
                (ListKind::Numbered, 0),
                (ListKind::Numbered, 0),
            ]
        );

        let Block::Para(quote) = &back.blocks[7] else {
            panic!("quote block");
        };
        assert_eq!(quote.style, ParaStyle::Quote);
        assert_eq!(quote.align, Align::Center);
        assert_eq!(quote.space_after_pt, 12.0);

        let Block::Table(table) = &back.blocks[8] else {
            panic!("table block");
        };
        assert!(table.header_row);
        assert_eq!(table.get(0, 0), Some("Region"));
        assert_eq!(table.get(1, 0), Some("North\n(second line)"));
        assert_eq!(table.get(1, 1), Some("42"));
        assert!(table.col_weights[0] > table.col_weights[1]);

        let Block::Para(restarted) = &back.blocks[9] else {
            panic!("restarted block");
        };
        assert_eq!(restarted.list, ListKind::Numbered);
    }

    #[test]
    fn docx_empty_document_and_escaping() {
        let mut doc = Document::new("Empty");
        doc.blocks.clear();
        let bytes = export_docx(&doc);
        let (back, _) = import_docx_bytes(&bytes).expect("reimport empty");
        assert_eq!(back.blocks.len(), 1);

        let doc = Document::from_plain_text("Escapes", "a < b & c > d \"quoted\" \u{1}bell");
        let bytes = export_docx(&doc);
        let document = part(&bytes, "word/document.xml");
        assert!(document.contains("a &lt; b &amp; c &gt; d"), "{document}");
        assert!(!document.contains('\u{1}'), "control char stripped");
        let (back, _) = import_docx_bytes(&bytes).expect("reimport escapes");
        assert_eq!(back.plain_text(), "a < b & c > d \"quoted\" bell");
    }

    #[test]
    fn xlsx_round_trips_through_importer() {
        let mut sheet = Sheet::new("Sales 2026");
        sheet.set(CellAddr::new(0, 0), "Region");
        sheet.set(CellAddr::new(1, 0), "Amount");
        sheet.set(CellAddr::new(0, 1), "North & <South>");
        sheet.set(CellAddr::new(1, 1), "1250.5");
        sheet.set(CellAddr::new(0, 2), "0042"); // numeric-looking text stays numeric input
        sheet.set(CellAddr::new(1, 2), "'0042"); // apostrophe text marker
        sheet.set(CellAddr::new(0, 3), "TRUE");
        sheet.set(CellAddr::new(1, 3), "=SUM(B2:B3)");
        sheet.set(CellAddr::new(0, 4), "=CONCAT(A2,\"!\")");
        sheet.set(CellAddr::new(1, 4), "=1/0");
        sheet.set(CellAddr::new(0, 5), "=A6"); // self cycle -> #CYCLE!
        sheet.set_format(
            CellAddr::new(0, 0),
            CellFormat {
                bold: true,
                fill: Some(0xD9E2F3),
                ..Default::default()
            },
        );
        sheet.set_format(
            CellAddr::new(1, 1),
            CellFormat {
                num_fmt: NumFmt::Currency,
                align_right: true,
                ..Default::default()
            },
        );
        sheet.set_format(
            CellAddr::new(3, 0),
            CellFormat {
                italic: true,
                ink: Some(0xC00000),
                ..Default::default()
            },
        );
        sheet.col_widths.insert(0, 180.0);

        let mut second = Sheet::new("Notes");
        second.set(CellAddr::new(0, 0), "Second sheet");
        second.set(CellAddr::new(2, 4), "0.25");
        second.set_format(
            CellAddr::new(2, 4),
            CellFormat {
                num_fmt: NumFmt::Percent,
                ..Default::default()
            },
        );

        let bytes = export_xlsx(&[sheet, second], 1);
        assert_eq!(detect_kind(&bytes).unwrap(), ImportKind::Xlsx);
        let names = part_names(&bytes);
        for expected in [
            "[Content_Types].xml",
            "_rels/.rels",
            "xl/workbook.xml",
            "xl/_rels/workbook.xml.rels",
            "xl/worksheets/sheet1.xml",
            "xl/worksheets/sheet2.xml",
            "xl/styles.xml",
            "xl/sharedStrings.xml",
            "docProps/core.xml",
        ] {
            assert!(
                names.iter().any(|n| n == expected),
                "{expected} in {names:?}"
            );
        }
        let sheet1 = part(&bytes, "xl/worksheets/sheet1.xml");
        assert!(sheet1.contains("<f>SUM(B2:B3)</f>"), "{sheet1}");
        assert!(
            sheet1.contains("t=\"str\""),
            "text formula result: {sheet1}"
        );
        assert!(sheet1.contains("#DIV/0!"), "{sheet1}");
        // Crabby-only #CYCLE! cached as a valid Excel error.
        assert!(!sheet1.contains("#CYCLE!"), "{sheet1}");
        let workbook = part(&bytes, "xl/workbook.xml");
        assert!(workbook.contains("activeTab=\"1\""), "{workbook}");
        assert!(workbook.contains("fullCalcOnLoad=\"1\""), "{workbook}");

        let (sheets, report) = import_xlsx_bytes(&bytes).expect("reimport xlsx");
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.active_sheet, 1);
        assert_eq!(sheets.len(), 2);
        let back = &sheets[0];
        assert_eq!(back.name, "Sales 2026");
        assert_eq!(
            back.value(CellAddr::new(0, 0)),
            CellValue::Text("Region".into())
        );
        assert_eq!(
            back.value(CellAddr::new(0, 1)),
            CellValue::Text("North & <South>".into())
        );
        assert_eq!(back.value(CellAddr::new(1, 1)), CellValue::Number(1250.5));
        assert_eq!(back.value(CellAddr::new(0, 2)), CellValue::Number(42.0));
        assert_eq!(
            back.value(CellAddr::new(1, 2)),
            CellValue::Text("0042".into()),
            "apostrophe text marker round-trips as text"
        );
        assert_eq!(back.value(CellAddr::new(0, 3)), CellValue::Bool(true));
        assert_eq!(back.input(CellAddr::new(1, 3)), "=SUM(B2:B3)");
        // SUM ignores the text cell B3 ('0042), as Excel does.
        assert_eq!(back.value(CellAddr::new(1, 3)), CellValue::Number(1250.5));
        assert_eq!(back.input(CellAddr::new(0, 4)), "=CONCAT(A2,\"!\")");
        assert_eq!(
            back.value(CellAddr::new(1, 4)),
            CellValue::Error("#DIV/0!".into())
        );
        let header = back.format(CellAddr::new(0, 0));
        assert!(header.bold);
        assert_eq!(header.fill, Some(0xD9E2F3));
        let money = back.format(CellAddr::new(1, 1));
        assert_eq!(money.num_fmt, NumFmt::Currency);
        assert!(money.align_right);
        let styled_empty = back.format(CellAddr::new(3, 0));
        assert!(styled_empty.italic);
        assert_eq!(styled_empty.ink, Some(0xC00000));
        assert!(
            (back.col_width(0) - 180.0).abs() < 8.0,
            "{}",
            back.col_width(0)
        );

        let notes = &sheets[1];
        assert_eq!(notes.name, "Notes");
        assert_eq!(
            notes.value(CellAddr::new(0, 0)),
            CellValue::Text("Second sheet".into())
        );
        assert_eq!(notes.format(CellAddr::new(2, 4)).num_fmt, NumFmt::Percent);
    }

    #[test]
    fn xlsx_sheet_names_sanitised_and_empty_workbook() {
        let sheets = vec![
            Sheet::new("Bad/Name: [x]"),
            Sheet::new("Bad_Name_ _x_"),
            Sheet::new(""),
            Sheet::new("A very long sheet name that exceeds the limit"),
        ];
        let bytes = export_xlsx(&sheets, 99);
        let (back, report) = import_xlsx_bytes(&bytes).expect("reimport names");
        let names: Vec<&str> = back.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names[0], "Bad_Name_ _x_");
        assert_ne!(names[1], names[0], "duplicates disambiguated");
        assert_eq!(names[2], "Sheet3");
        assert!(names[3].chars().count() <= 31, "{}", names[3]);
        assert_eq!(report.active_sheet, 3, "active tab clamped");

        let bytes = export_xlsx(&[], 0);
        let (back, _) = import_xlsx_bytes(&bytes).expect("reimport empty workbook");
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, "Sheet1");
    }

    #[test]
    fn demo_models_export_and_reimport() {
        let bytes = export_docx(&Document::demo());
        let (back, report) = import_docx_bytes(&bytes).expect("demo docx");
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(back.title, "Harbor Launch Brief");
        assert!(back.plain_text().contains("Writer, Sheets and Slides"));

        let bytes = export_xlsx(&[Sheet::demo()], 0);
        let (sheets, report) = import_xlsx_bytes(&bytes).expect("demo xlsx");
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(sheets.len(), 1);
        assert!(!sheets[0].cells.is_empty());
    }
}
