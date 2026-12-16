//! Generated sample PDF used for first-run, tests and screenshot
//! QA when no file is given. A real, valid PDF 1.4 document
//! (3 pages, outline tree, Info metadata, standard Helvetica) —
//! it goes through exactly the same open/render/search path as a
//! user file, so the screenshots are honest.

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

fn text_block(lines: &[(f32, f32, f32, &str)]) -> String {
    // (x, y, size, text) — navy headings are drawn by caller ops.
    let mut out = String::new();
    for (x, y, size, text) in lines {
        out.push_str(&format!(
            "BT /F1 {size} Tf 0.07 0.13 0.24 rg {x} {y} Td ({}) Tj ET\n",
            escape(text)
        ));
    }
    out
}

/// Build the sample document bytes.
pub fn sample_pdf() -> Vec<u8> {
    // Page content streams. US Letter 612x792 pt.
    let page1 = format!(
        "0.07 0.13 0.24 rg 0 700 612 92 re f\n\
         0.94 0.39 0.14 rg 0 692 612 8 re f\n\
         BT /F1 30 Tf 1 1 1 rg 56 738 Td (Crabby PDF) Tj ET\n\
         BT /F1 14 Tf 0.85 0.90 0.97 rg 56 714 Td (Reader and editor-lite for the Crabby suite) Tj ET\n\
         {}\
         0.98 0.85 0.55 rg 56 470 500 64 re f\n\
         {}\
         0.07 0.13 0.24 RG 2 w 56 330 500 96 re S\n\
         {}",
        text_block(&[
            (56.0, 640.0, 19.0, "Welcome"),
            (
                56.0,
                608.0,
                13.0,
                "This page was rendered by the CrabbyFiles PDF engine:",
            ),
            (
                56.0,
                588.0,
                13.0,
                "pure Rust, own UI engine, no C and no webview."
            ),
            (
                56.0,
                556.0,
                13.0,
                "Use the outline on the left, search with Ctrl+F,"
            ),
            (
                56.0,
                536.0,
                13.0,
                "zoom with Ctrl+plus, and add highlights and notes."
            ),
        ]),
        text_block(&[
            (76.0, 505.0, 14.0, "Highlighted passage"),
            (
                76.0,
                484.0,
                12.0,
                "Annotations live in a sidecar file next to the PDF."
            ),
        ]),
        text_block(&[
            (76.0, 398.0, 14.0, "Reading checklist"),
            (76.0, 374.0, 12.0, "Page navigation, fit page and fit width"),
            (76.0, 354.0, 12.0, "Bookmarks, text search, recent files, print setup"),
        ]),
    );
    let page2 = format!(
        "0.07 0.13 0.24 rg 0 700 612 92 re f\n\
         0.94 0.39 0.14 rg 0 692 612 8 re f\n\
         BT /F1 24 Tf 1 1 1 rg 56 736 Td (Search and annotations) Tj ET\n\
         {}",
        text_block(&[
            (
                56.0,
                640.0,
                13.0,
                "Search finds text across every page and jumps"
            ),
            (
                56.0,
                620.0,
                13.0,
                "straight to the match. Try searching for the"
            ),
            (
                56.0,
                600.0,
                13.0,
                "word crabby: it appears on all three pages."
            ),
            (
                56.0,
                560.0,
                13.0,
                "Highlights keep their page and rectangle in"
            ),
            (
                56.0,
                540.0,
                13.0,
                "points, so they survive zoom and rotation."
            ),
            (
                56.0,
                500.0,
                13.0,
                "Notes pin a short comment to a spot on the"
            ),
            (56.0, 480.0, 13.0, "page. Both are saved as readable JSON."),
        ])
    );
    let page3 = format!(
        "0.07 0.13 0.24 rg 0 700 612 92 re f\n\
         0.94 0.39 0.14 rg 0 692 612 8 re f\n\
         BT /F1 24 Tf 1 1 1 rg 56 736 Td (Print and recent files) Tj ET\n\
         {}",
        text_block(&[
            (
                56.0,
                640.0,
                13.0,
                "Print setup covers paper, orientation, copies,"
            ),
            (
                56.0,
                620.0,
                13.0,
                "page ranges like 1-3,5 and fit-to-page scaling."
            ),
            (
                56.0,
                580.0,
                13.0,
                "Recent files remember where you left off,"
            ),
            (
                56.0,
                560.0,
                13.0,
                "including the last page you were reading."
            ),
            (
                56.0,
                520.0,
                13.0,
                "Crabby PDF is part of the Crabby suite, next to"
            ),
            (56.0, 500.0, 13.0, "CrabbyFiles, Terminal and Task Manager."),
            (
                56.0,
                460.0,
                13.0,
                "This sample also carries a small form: open"
            ),
            (
                56.0,
                440.0,
                13.0,
                "Document tools, then Forms, to fill it in and"
            ),
            (56.0, 420.0, 13.0, "export the values as XFDF."),
        ])
    );

    // Objects: 1 catalog, 2 pages, 3-5 page dicts, 6-8 contents,
    // 9 font, 10 info, 11 outlines root, 12-14 outline items,
    // 15 AcroForm, 16-18 form fields, 19-20 widget annotations.
    let objects: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R /Outlines 11 0 R /PageMode /UseOutlines /AcroForm 15 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".into(),
        page_dict_with_widgets(6),
        page_dict(7),
        page_dict(8),
        stream(&page1),
        stream(&page2),
        stream(&page3),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .into(),
        "<< /Title (Crabby PDF Sample) /Author (Crabby suite) /Creator (crabby-pdf) >>".into(),
        "<< /Type /Outlines /First 12 0 R /Last 14 0 R /Count 3 >>".into(),
        "<< /Title (Welcome) /Parent 11 0 R /Next 13 0 R /Dest [3 0 R /XYZ 0 792 0] >>".into(),
        "<< /Title (Search and annotations) /Parent 11 0 R /Prev 12 0 R /Next 14 0 R /Dest [4 0 R /XYZ 0 792 0] >>".into(),
        "<< /Title (Print and recent files) /Parent 11 0 R /Prev 13 0 R /Dest [5 0 R /XYZ 0 792 0] >>".into(),
        // AcroForm: a required text field, a checkbox and a
        // choice, so the Forms dialog has real fields to fill
        // on first run (values export as XFDF/FDF).
        "<< /Fields [16 0 R 17 0 R 18 0 R] /NeedAppearances true >>".into(),
        "<< /FT /Tx /T (full_name) /TU (Your full name) /Ff 2 /MaxLen 60 /Kids [19 0 R] >>".into(),
        "<< /FT /Btn /T (agree) /TU (I agree) /V /Off /Kids [20 0 R] >>".into(),
        "<< /FT /Ch /T (color) /TU (Favourite colour) /Opt [(red) (green) (blue)] /V (green) >>".into(),
        "<< /Type /Annot /Subtype /Widget /Rect [56 300 320 324] /Parent 16 0 R >>".into(),
        "<< /Type /Annot /Subtype /Widget /Rect [56 264 74 282] /Parent 17 0 R >>".into(),
    ];

    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{body}\nendobj\n", i + 1));
    }
    let xref = pdf.len();
    pdf.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
    pdf.push_str("0000000000 65535 f \n");
    for off in &offsets {
        pdf.push_str(&format!("{off:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R /Info 10 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    ));
    pdf.into_bytes()
}

fn page_dict_with_widgets(contents: u32) -> String {
    format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
         /Resources << /Font << /F1 9 0 R >> >> /Contents {contents} 0 R \
         /Annots [19 0 R 20 0 R] >>"
    )
}

fn page_dict(contents: u32) -> String {
    format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
         /Resources << /Font << /F1 9 0 R >> >> /Contents {contents} 0 R >>"
    )
}

fn stream(content: &str) -> String {
    format!(
        "<< /Length {} >>\nstream\n{content}endstream",
        content.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_is_a_pdf_with_xref() {
        let bytes = sample_pdf();
        assert!(bytes.starts_with(b"%PDF-1.4"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("%%EOF"));
        assert!(text.contains("/Outlines 11 0 R"));
    }
}
