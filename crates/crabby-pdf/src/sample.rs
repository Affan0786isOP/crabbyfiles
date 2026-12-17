//! Generated sample PDFs used for first-run, tests and
//! screenshot QA when no file is given: a plain PDF 1.4
//! document (3 pages, outline tree, Info metadata, standard
//! Helvetica), a PDF 1.5 document whose catalog/pages/
//! outline/form live in an object stream behind an xref
//! stream. Both go through exactly the same open/render/
//! search path as a user file, so the screenshots are honest.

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

/// zlib stream of stored (uncompressed) DEFLATE blocks — a
/// valid FlateDecode payload without a compressor dependency.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    if data.is_empty() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    for (idx, chunk) in data.chunks(65535).enumerate() {
        let last = (idx + 1) * 65535 >= data.len();
        out.push(u8::from(last));
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

/// A PDF 1.5 document the way real producers write one: the
/// catalog, page tree, pages, font, outline, AcroForm, field,
/// widget and Info objects live inside a FlateDecode object
/// stream, and the cross-reference is a FlateDecode xref
/// stream (`/W [1 4 2]`, PNG predictor 12) with type-0/1/2
/// entries. Only the two content streams, the object stream
/// and the xref stream are plain indirect objects. Used by
/// tests and screenshot QA (`CRABBY_PDF_SAMPLE=objstm`) so the
/// compressed path is exercised exactly like a user file.
pub fn compressed_sample_pdf() -> Vec<u8> {
    let page1 = format!(
        "0.07 0.13 0.24 rg 0 700 612 92 re f\n\
         0.94 0.39 0.14 rg 0 692 612 8 re f\n\
         BT /F1 30 Tf 1 1 1 rg 56 738 Td (Compressed PDF) Tj ET\n\
         BT /F1 14 Tf 0.85 0.90 0.97 rg 56 714 Td (Catalog, pages, outline and form in an object stream) Tj ET\n\
         {}\
         0.98 0.85 0.55 rg 56 470 500 64 re f\n\
         {}\
         0.07 0.13 0.24 RG 2 w 56 330 500 96 re S\n\
         1 1 1 rg 56 268 264 24 re f\n\
         0.07 0.13 0.24 RG 1 w 56 268 264 24 re S\n\
         {}",
        text_block(&[
            (56.0, 640.0, 19.0, "Object streams, found"),
            (
                56.0,
                608.0,
                13.0,
                "This crabby page dictionary lives inside an object stream,",
            ),
            (
                56.0,
                588.0,
                13.0,
                "behind a cross-reference stream. Search still finds it.",
            ),
            (
                56.0,
                556.0,
                13.0,
                "The outline on the left and the form field below",
            ),
            (56.0, 536.0, 13.0, "were compressed objects too."),
        ]),
        text_block(&[
            (76.0, 505.0, 14.0, "Searchable quokka"),
            (
                76.0,
                484.0,
                12.0,
                "Try Ctrl+F for quokka: only this page mentions it.",
            ),
        ]),
        text_block(&[
            (76.0, 398.0, 14.0, "What to check"),
            (76.0, 374.0, 12.0, "Bookmarks jump, search hits, the form fills"),
            (76.0, 354.0, 12.0, "Full name field (from the object stream):"),
        ]),
    );
    let page2 = format!(
        "0.07 0.13 0.24 rg 0 700 612 92 re f\n\
         0.94 0.39 0.14 rg 0 692 612 8 re f\n\
         BT /F1 24 Tf 1 1 1 rg 56 736 Td (Second compressed page) Tj ET\n\
         {}",
        text_block(&[
            (
                56.0,
                640.0,
                13.0,
                "A second crabby page, also reached through the",
            ),
            (56.0, 620.0, 13.0, "object stream and the xref stream."),
            (
                56.0,
                580.0,
                13.0,
                "Incremental updates can still append plain objects",
            ),
            (56.0, 560.0, 13.0, "on top of this file."),
        ]),
    );

    // Objects hidden in the object stream (15): catalog, pages,
    // both page dicts, font, outlines root + items, AcroForm,
    // field, widget, Info.
    let contained: Vec<(u32, String)> = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R /Outlines 8 0 R /PageMode /UseOutlines /AcroForm 11 0 R >>".into()),
        (2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into()),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 7 0 R >> >> /Contents 5 0 R /Annots [13 0 R] >>".into()),
        (4, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 7 0 R >> >> /Contents 6 0 R >>".into()),
        (7, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into()),
        (8, "<< /Type /Outlines /First 9 0 R /Last 10 0 R /Count 2 >>".into()),
        (9, "<< /Title (Compressed chapter) /Parent 8 0 R /Next 10 0 R /Dest [3 0 R /XYZ 0 792 0] >>".into()),
        (10, "<< /Title (Form chapter) /Parent 8 0 R /Prev 9 0 R /Dest [4 0 R /XYZ 0 792 0] >>".into()),
        (11, "<< /Fields [12 0 R] /NeedAppearances true >>".into()),
        (12, "<< /FT /Tx /T (full_name) /TU (Your full name) /Ff 2 /MaxLen 60 /V (Ada Lovelace) /Kids [13 0 R] >>".into()),
        (13, "<< /Type /Annot /Subtype /Widget /Rect [56 268 320 292] /Parent 12 0 R /P 3 0 R /DA (0 0 0 rg /Helv 11 Tf) /F 4 >>".into()),
        (14, "<< /Title (Compressed Crabby PDF) /Author (Crabby suite) /Creator (crabby-pdf) >>".into()),
    ];
    let mut header = String::new();
    let mut bodies = String::new();
    for (num, body) in &contained {
        header.push_str(&format!("{num} {} ", bodies.len()));
        bodies.push_str(body);
        bodies.push('\n');
    }
    let objstm_plain = format!("{header}{bodies}");
    let objstm_data = zlib_stored(objstm_plain.as_bytes());
    let objstm = format!(
        "<< /Type /ObjStm /N {} /First {} /Length {} /Filter /FlateDecode >>\nstream\n",
        contained.len(),
        header.len(),
        objstm_data.len()
    );

    let mut pdf: Vec<u8> = b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets: std::collections::BTreeMap<u32, usize> = Default::default();
    let mut write_plain = |pdf: &mut Vec<u8>, num: u32, dict: &str, stream: &[u8]| {
        offsets.insert(num, pdf.len());
        pdf.extend_from_slice(format!("{num} 0 obj\n{dict}").as_bytes());
        pdf.extend_from_slice(stream);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
    };
    // Content streams (5, 6) cannot live in an object stream.
    write_plain(
        &mut pdf,
        5,
        &format!("<< /Length {} >>\nstream\n", page1.len()),
        page1.as_bytes(),
    );
    write_plain(
        &mut pdf,
        6,
        &format!("<< /Length {} >>\nstream\n", page2.len()),
        page2.as_bytes(),
    );
    write_plain(&mut pdf, 15, &objstm, &objstm_data);

    // Xref stream (16): /W [1 4 2], /Index [0 17], predictor
    // 12 with one filter byte (0 = None) per 7-byte entry.
    let contained_index: std::collections::BTreeMap<u32, u32> = contained
        .iter()
        .enumerate()
        .map(|(i, (num, _))| (*num, i as u32))
        .collect();
    let xref_offset = pdf.len();
    let mut rows: Vec<u8> = Vec::new();
    for num in 0..17u32 {
        rows.push(0); // PNG filter: None
        if num == 0 {
            rows.extend_from_slice(&[0, 0, 0, 0, 0, 0xff, 0xff]);
        } else if let Some(index) = contained_index.get(&num) {
            rows.push(2);
            rows.extend_from_slice(&15u32.to_be_bytes());
            rows.extend_from_slice(&(*index as u16).to_be_bytes());
        } else {
            let offset = if num == 16 {
                xref_offset
            } else {
                offsets[&num]
            };
            rows.push(1);
            rows.extend_from_slice(&(offset as u32).to_be_bytes());
            rows.extend_from_slice(&0u16.to_be_bytes());
        }
    }
    let xref_data = zlib_stored(&rows);
    pdf.extend_from_slice(
        format!(
            "16 0 obj\n<< /Type /XRef /Size 17 /Root 1 0 R /Info 14 0 R \
             /W [1 4 2] /Index [0 17] /Length {} /Filter /FlateDecode \
             /DecodeParms << /Predictor 12 /Columns 7 >> >>\nstream\n",
            xref_data.len()
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(&xref_data);
    pdf.extend_from_slice(
        format!("\nendstream\nendobj\nstartxref\n{xref_offset}\n%%EOF\n").as_bytes(),
    );
    pdf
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

/// An owner-restricted encrypted PDF the way Acrobat/Ghostscript
/// write one: `/V 2 /R 3`, RC4-128, empty user password (opens
/// without a prompt), owner password set, permissions locked
/// down (`/P -3904`). Every string and the content stream are
/// RC4-encrypted under their per-object keys; the encryption
/// dictionary (20) and file ID are not. Used by tests and
/// screenshot QA (`CRABBY_PDF_SAMPLE=encrypted`) so the
/// decryption path is exercised exactly like a user file.
pub fn encrypted_sample_pdf() -> Vec<u8> {
    encrypted_sample(
        b"",
        "Encrypted PDF",
        "Owner-restricted, no open password",
        "Decrypted in memory",
        [
            "This page, its outline, search text and form field were",
            "RC4-128 encrypted. The secret rendezvous word is quokka.",
            "The original file is untouched; decryption is read-only.",
        ],
        "Encrypted Crabby PDF",
        "Decrypted chapter",
    )
}

/// The same encrypted document with a non-empty user password
/// (`crabby-user`; owner `crabby-owner`), so opening it needs
/// the password prompt. Used by tests and screenshot QA
/// (`CRABBY_PDF_SAMPLE=locked`, `CRABBY_PDF_DIALOG=password` /
/// `password-error`) so the prompt path is exercised exactly
/// like a user file. The password is a published sample
/// credential, not a secret.
pub fn password_sample_pdf() -> Vec<u8> {
    encrypted_sample(
        b"crabby-user",
        "Password-protected PDF",
        "User password required to open",
        "Unlocked with the prompt",
        [
            "This page only decrypted after the password prompt",
            "authenticated. The secret rendezvous word is quokka.",
            "The password was used once and never stored.",
        ],
        "Password-protected Crabby PDF",
        "Unlocked chapter",
    )
}

#[allow(clippy::too_many_arguments)]
fn encrypted_sample(
    user_password: &[u8],
    heading: &str,
    subtitle: &str,
    section: &str,
    lines: [&str; 3],
    title: &str,
    outline_title: &str,
) -> Vec<u8> {
    use crate::decrypt::{entries_r234, map_strings_in_body, md5, rc4};
    let content = format!(
        "0.07 0.13 0.24 rg 0 700 612 92 re f\n\
         0.94 0.39 0.14 rg 0 692 612 8 re f\n\
         BT /F1 30 Tf 1 1 1 rg 56 738 Td ({heading}) Tj ET\n\
         BT /F1 14 Tf 0.85 0.90 0.97 rg 56 714 Td ({subtitle}) Tj ET\n\
         {}\
         0.98 0.85 0.55 rg 56 470 500 64 re f\n\
         {}",
        text_block(&[
            (56.0, 640.0, 19.0, section),
            (56.0, 608.0, 13.0, lines[0]),
            (56.0, 588.0, 13.0, lines[1]),
            (56.0, 556.0, 13.0, lines[2]),
        ]),
        text_block(&[
            (76.0, 505.0, 14.0, "Standard security handler"),
            (
                76.0,
                484.0,
                12.0,
                "R3 file key, per-object RC4 keys, Standard handler.",
            ),
        ]),
    );
    let id: [u8; 16] = *b"crabby-encrypted";
    let permissions = -3904;
    let (o, u, file_key) = entries_r234(
        user_password,
        b"crabby-owner",
        permissions,
        &id,
        3,
        16,
        true,
    );
    let object_key = |num: u32| -> Vec<u8> {
        let mut input = file_key.clone();
        input.extend_from_slice(&num.to_le_bytes()[..3]);
        input.extend_from_slice(&0u16.to_le_bytes());
        md5(&input)[..16].to_vec()
    };
    // (number, body, stream) — strings in bodies and the
    // content stream get encrypted; object 20 is the
    // encryption dictionary itself and stays plain.
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02X}")).collect() };
    let objects: Vec<(u32, String, Option<Vec<u8>>)> = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R /PageMode /UseOutlines /AcroForm 11 0 R >>".into(), None),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(), None),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 9 0 R >> >> /Contents 4 0 R /Annots [13 0 R] >>".into(), None),
        (4, format!("<< /Length {} >>", content.len()), Some(content.into_bytes())),
        (6, format!("<< /Title ({title}) /Author (Crabby suite) /Creator (crabby-pdf) >>"), None),
        (7, "<< /Type /Outlines /First 8 0 R /Last 8 0 R /Count 1 >>".into(), None),
        (8, format!("<< /Title ({outline_title}) /Parent 7 0 R /Dest [3 0 R /XYZ 0 792 0] >>"), None),
        (9, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(), None),
        (11, "<< /Fields [12 0 R] /NeedAppearances true >>".into(), None),
        (12, "<< /FT /Tx /T (full_name) /TU (Your full name) /V (Ada Lovelace) /Kids [13 0 R] >>".into(), None),
        (13, "<< /Type /Annot /Subtype /Widget /Rect [56 300 320 324] /Parent 12 0 R /P 3 0 R /F 4 >>".into(), None),
        (20, format!(
            "<< /Filter /Standard /V 2 /Length 128 /R 3 /P {permissions} /O <{}> /U <{}> >>",
            hex(&o),
            hex(&u)
        ), None),
    ];
    let mut pdf: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets: std::collections::BTreeMap<u32, usize> = Default::default();
    for (num, body, stream) in &objects {
        offsets.insert(*num, pdf.len());
        pdf.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        if *num == 20 {
            pdf.extend_from_slice(body.as_bytes());
        } else {
            let key = object_key(*num);
            let encrypted = map_strings_in_body(body.as_bytes(), &mut |s| rc4(&key, s))
                .expect("sample object body parses");
            pdf.extend_from_slice(&encrypted);
        }
        if let Some(stream) = stream {
            pdf.extend_from_slice(b"\nstream\n");
            pdf.extend_from_slice(&rc4(&object_key(*num), stream));
            pdf.extend_from_slice(b"\nendstream");
        }
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend_from_slice(b"xref\n0 21\n0000000000 65535 f \n");
    for num in 1..21u32 {
        match offsets.get(&num) {
            Some(off) => pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes()),
            None => pdf.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size 21 /Root 1 0 R /Info 6 0 R /Encrypt 20 0 R \
             /ID [<{}><{}>] >>\nstartxref\n{xref}\n%%EOF\n",
            hex(&id),
            hex(&id)
        )
        .as_bytes(),
    );
    pdf
}

/// A linearized ("Fast Web View") PDF the way Acrobat writes
/// one (ISO 32000 Annex F): linearization dictionary first,
/// then the first-page cross-reference table (its trailer's
/// `/Prev` points at the main xref), the hint stream, the
/// first page's objects, the remaining objects, and finally
/// the main cross-reference table holding only the remaining
/// objects, its trailer `/Prev` pointing back at the
/// first-page xref. `startxref` points at the main xref, so a
/// reader must merge both sections to see every object.
pub fn linearized_sample_pdf() -> Vec<u8> {
    let page1 = format!(
        "0.07 0.13 0.24 rg 0 700 612 92 re f\n\
         BT /F1 30 Tf 1 1 1 rg 56 738 Td (Linearized PDF) Tj ET\n\
         {}",
        text_block(&[
            (56.0, 640.0, 19.0, "First page first"),
            (
                56.0,
                608.0,
                13.0,
                "The first-page xref and hint stream precede this page;",
            ),
            (
                56.0,
                588.0,
                13.0,
                "the main xref at the end completes the object map.",
            ),
        ]),
    );
    let page2 = format!(
        "0.07 0.13 0.24 rg 0 700 612 92 re f\n\
         BT /F1 24 Tf 1 1 1 rg 56 736 Td (Second linearized page) Tj ET\n\
         {}",
        text_block(&[
            (
                56.0,
                640.0,
                13.0,
                "This page object lives in the main xref section only.",
            ),
            (56.0, 620.0, 13.0, "Search still finds the word rendezvous."),
        ]),
    );
    let bodies: std::collections::BTreeMap<u32, String> = [
        (2, "<< /Type /Catalog /Pages 3 0 R /Outlines 10 0 R /PageMode /UseOutlines >>".into()),
        (3, "<< /Type /Pages /Kids [4 0 R 6 0 R] /Count 2 >>".into()),
        (4, "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 8 0 R >> >> /Contents 5 0 R >>".into()),
        (5, stream(&page1)),
        (6, "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 8 0 R >> >> /Contents 7 0 R >>".into()),
        (7, stream(&page2)),
        (8, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into()),
        (10, "<< /Type /Outlines /First 11 0 R /Last 11 0 R /Count 1 >>".into()),
        (11, "<< /Title (Linearized chapter) /Parent 10 0 R /Dest [4 0 R /XYZ 0 792 0] >>".into()),
        (12, "<< /Title (Linearized Crabby PDF) /Author (Crabby suite) >>".into()),
    ]
    .into_iter()
    .collect();
    let hint = [0u8; 64];
    build_linearized(&bodies, &hint)
}

fn build_linearized(bodies: &std::collections::BTreeMap<u32, String>, hint: &[u8]) -> Vec<u8> {
    // Fixed-width numeric fields in the linearization dict so
    // patching offsets cannot shift the layout.
    let lin = |total: usize, hint_at: usize, first_end: usize, main_xref: usize| -> String {
        format!(
            "1 0 obj\n<< /Linearized 1.0 /L {total:010} /H [{hint_at:010} {}] /O 4 \
             /E {first_end:010} /N 2 /T {main_xref:010} >>\nendobj\n",
            hint.len()
        )
    };
    let mut pdf: Vec<u8> = b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let lin_at = pdf.len();
    pdf.extend_from_slice(lin(0, 0, 0, 0).as_bytes());
    // First-page xref: entries are fixed-width, so reserve the
    // exact space and patch offsets in afterwards.
    let first_xref = pdf.len();
    let first_nums = [1u32, 2, 3, 4, 5, 8, 9];
    let xref_section =
        |nums: &[u32], offsets: &std::collections::BTreeMap<u32, usize>, prev: usize| -> Vec<u8> {
            let mut out = b"xref\n".to_vec();
            let mut i = 0;
            while i < nums.len() {
                let start = nums[i];
                let mut j = i;
                while j + 1 < nums.len() && nums[j + 1] == nums[j] + 1 {
                    j += 1;
                }
                out.extend_from_slice(format!("{start} {}\n", j - i + 1).as_bytes());
                for num in &nums[i..=j] {
                    let off = offsets.get(num).copied().unwrap_or(0);
                    out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
                }
                i = j + 1;
            }
            out.extend_from_slice(
                format!("trailer\n<< /Size 13 /Root 2 0 R /Info 12 0 R /Prev {prev:010} >>\n")
                    .as_bytes(),
            );
            out
        };
    let empty = std::collections::BTreeMap::new();
    let first_xref_len = xref_section(&first_nums, &empty, 0).len();
    pdf.resize(pdf.len() + first_xref_len, b' ');
    let mut offsets: std::collections::BTreeMap<u32, usize> = Default::default();
    offsets.insert(1, lin_at);
    // Hint stream, then first-page objects.
    offsets.insert(9, pdf.len());
    let hint_at = pdf.len();
    pdf.extend_from_slice(
        format!(
            "9 0 obj\n<< /Length {} /S {} >>\nstream\n",
            hint.len(),
            hint.len()
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(hint);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");
    for num in [2u32, 3, 4, 5, 8] {
        offsets.insert(num, pdf.len());
        pdf.extend_from_slice(format!("{num} 0 obj\n{}\nendobj\n", bodies[&num]).as_bytes());
    }
    let first_end = pdf.len();
    for num in [6u32, 7, 10, 11, 12] {
        offsets.insert(num, pdf.len());
        pdf.extend_from_slice(format!("{num} 0 obj\n{}\nendobj\n", bodies[&num]).as_bytes());
    }
    let main_xref = pdf.len();
    let main_nums = [6u32, 7, 10, 11, 12];
    pdf.extend_from_slice(&xref_section(&main_nums, &offsets, first_xref));
    pdf.extend_from_slice(format!("startxref\n{main_xref}\n%%EOF\n").as_bytes());
    let total = pdf.len();
    // Patch the first xref and linearization dictionary in
    // place (identical widths by construction).
    let first = xref_section(&first_nums, &offsets, main_xref);
    assert_eq!(first.len(), first_xref_len);
    pdf[first_xref..first_xref + first.len()].copy_from_slice(&first);
    let lin_text = lin(total, hint_at, first_end, main_xref);
    pdf[lin_at..lin_at + lin_text.len()].copy_from_slice(lin_text.as_bytes());
    pdf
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
