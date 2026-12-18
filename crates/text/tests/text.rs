use crabby_text::{graphemes, word_boundaries, words, Font};

fn load_dejavu() -> Option<Font> {
    let path = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf";
    let bytes = std::fs::read(path).ok()?;
    Some(Font::load(bytes).expect("DejaVuSans should parse"))
}

#[test]
fn parses_dejavu_metrics() {
    let Some(font) = load_dejavu() else { return };
    assert_eq!(font.units_per_em(), 2048);
    assert!(font.num_glyphs() > 1000);
    assert!(font.ascender() > 0);
    assert!(font.descender() < 0);
}

#[test]
fn cmap_and_advances() {
    let Some(font) = load_dejavu() else { return };
    let a = font.glyph_id('A');
    let b = font.glyph_id('B');
    assert_ne!(a, 0, "'A' must map to a real glyph");
    assert_ne!(a, b);
    assert!(font.advance(a) > 0.0);
    // 'i' is narrower than 'm' in DejaVu Sans.
    assert!(font.advance(font.glyph_id('i')) < font.advance(font.glyph_id('m')));
    // Unmapped private-use code point falls back to .notdef (or a real
    // glyph if the font maps it); either way it must not panic.
    let _ = font.glyph_id('\u{E000}');
    // Beyond-BMP lookup exercises format 12 when present.
    let _ = font.glyph_id('\u{1F600}');
}

#[test]
fn outlines_simple_and_composite() {
    let Some(font) = load_dejavu() else { return };
    let a = font.outline(font.glyph_id('A'));
    assert!(!a.is_empty());
    assert!(a.contours.len() >= 2, "'A' has outer + counter contours");
    let (x0, y0, x1, y1) = a.bounds().unwrap();
    assert!(x1 > x0 && y1 > y0 && y0 >= -10.0);

    // 'é' is typically a composite glyph (e + acute).
    let e_acute = font.outline(font.glyph_id('é'));
    assert!(!e_acute.is_empty());
    assert!(e_acute.contours.len() >= 2);

    // Space has an advance but no outline.
    let space = font.glyph_id(' ');
    assert!(font.advance(space) > 0.0);
    assert!(font.outline(space).is_empty());
}

#[test]
fn rasterizes_with_coverage() {
    let Some(font) = load_dejavu() else { return };
    let bmp = font.rasterize(font.glyph_id('A'), 32.0);
    assert!(!bmp.is_empty());
    assert!(bmp.width >= 10 && bmp.width <= 32);
    assert!(bmp.height >= 15 && bmp.height <= 32);
    assert_eq!(bmp.data.len(), (bmp.width * bmp.height) as usize);
    let covered: u32 = bmp.data.iter().map(|&v| v as u32).sum();
    assert!(covered > 0, "some pixels must be covered");
    assert!(bmp.data.iter().any(|&v| v == 255), "interior fully covered");
    assert!(
        bmp.data.iter().any(|&v| v > 0 && v < 255),
        "edges antialiased"
    );
    // The counter (hole) of 'A' should contain transparent pixels inside
    // the bounding box.
    assert!(bmp.data.iter().any(|&v| v == 0));

    // Larger size -> larger bitmap.
    let big = font.rasterize(font.glyph_id('A'), 64.0);
    assert!(big.width > bmp.width && big.height > bmp.height);

    // Space rasterizes to nothing.
    assert!(font.rasterize(font.glyph_id(' '), 32.0).is_empty());
}

#[test]
fn measures_text() {
    let Some(font) = load_dejavu() else { return };
    let w = font.measure("Hello", 20.0);
    assert!(w > 30.0 && w < 90.0, "width was {w}");
    assert!(font.measure("Hello Hello", 20.0) > w);
    assert!((font.measure("A", 20.0) - font.advance_px(font.glyph_id('A'), 20.0)).abs() < 0.01);
    assert_eq!(font.measure("", 20.0), 0.0);
}

#[test]
fn rejects_garbage() {
    assert!(Font::load(vec![0u8; 4]).is_err());
    assert!(Font::load(b"OTTO".to_vec()).is_err());
    assert!(Font::load(Vec::new()).is_err());
}

#[test]
fn grapheme_segmentation() {
    assert_eq!(graphemes("abc"), vec!["a", "b", "c"]);
    // Combining acute stays with its base.
    assert_eq!(graphemes("e\u{301}x"), vec!["e\u{301}", "x"]);
    // CRLF is one cluster.
    assert_eq!(graphemes("a\r\nb"), vec!["a", "\r\n", "b"]);
    // ZWJ family emoji is one cluster.
    let family = "👨\u{200D}👩\u{200D}👧";
    assert_eq!(graphemes(family), vec![family]);
    // Regional indicators pair into flags.
    assert_eq!(graphemes("🇮🇳🇺🇸"), vec!["🇮🇳", "🇺🇸"]);
    assert_eq!(graphemes("🇮🇳x"), vec!["🇮🇳", "x"]);
    // Skin-tone modifier attaches.
    assert_eq!(graphemes("👍🏽!"), vec!["👍🏽", "!"]);
    // Keycap sequence.
    assert_eq!(graphemes("1\u{FE0F}\u{20E3}"), vec!["1\u{FE0F}\u{20E3}"]);
    // Devanagari: consonant + virama + consonant + vowel sign — marks
    // attach (basic subset; full conjunct rules come with shaping).
    let g = graphemes("नमस्ते");
    assert!(g.len() < "नमस्ते".chars().count());
    assert_eq!(g.concat(), "नमस्ते");
    assert_eq!(graphemes(""), Vec::<&str>::new());
}

#[test]
fn word_segmentation() {
    assert_eq!(words("hello, world!"), vec!["hello", "world"]);
    assert_eq!(words("don't stop"), vec!["don't", "stop"]);
    assert_eq!(words("file_name-2.txt"), vec!["file_name", "2", "txt"]);
    assert_eq!(words("  spaces  "), vec!["spaces"]);
    assert_eq!(words(""), Vec::<&str>::new());
    let bounds = word_boundaries("hi there");
    assert_eq!(bounds.first(), Some(&0));
    assert_eq!(bounds.last(), Some(&8));
}

#[test]
fn embedded_font_end_to_end() {
    let font = crabby_text::embedded_fallback_font().expect("embedded font");
    assert!(font.has_glyph('A'));
    assert!(!font.coverage().is_empty());
    let bmp = font.rasterize(font.glyph_id('A'), 32.0);
    assert!(!bmp.is_empty() && bmp.ink_ratio() > 0.05);
    let shaper = crabby_text::Shaper::from_font(&font);
    assert_eq!(shaper.shape(&font, "Hello").len(), 5);
    assert!(shaper.measure_shaped(&font, "Hello", 16.0) > 0.0);
    // Hostile sizes never panic or allocate absurdly. Rasterizing
    // at 1e9px is capped to empty; measuring is pure arithmetic and
    // stays finite/positive.
    for size in [f32::NAN, f32::INFINITY, -1.0, 1e9] {
        assert!(font.rasterize(font.glyph_id('A'), size).is_empty());
    }
    for size in [f32::NAN, f32::INFINITY, -1.0] {
        assert_eq!(font.measure("Hello", size), 0.0);
    }
    assert!(font.measure("Hello", 1e9).is_finite());
}

#[test]
fn unicode_surface() {
    use crabby_text::*;
    assert_eq!(grapheme_count("e\u{301}\u{1F1E6}\u{1F1E7}x"), 3);
    assert_eq!(truncate_graphemes("abcdef", 3), "abc");
    assert_eq!(base_direction("\u{05D0}bc"), BaseDirection::Rtl);
    assert!(!level_runs("abc \u{05D0}", BaseDirection::Auto).is_empty());
    let lines = break_lines("the quick brown fox", 9.0, |s| s.chars().count() as f32);
    assert!(lines.iter().all(|l| l.chars().count() <= 9));
}
