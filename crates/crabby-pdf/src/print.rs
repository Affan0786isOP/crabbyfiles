//! Print settings model (dialog state + validation + page
//! expansion). Honest scope: P1 models and validates print
//! setup and can render pages to images at print scale; it
//! does not yet talk to an OS print spooler (Windows GDI /
//! CUPS / macOS print are a later platform slice).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaperSize {
    Letter,
    A4,
    Legal,
    A3,
}

impl PaperSize {
    pub fn label(&self) -> &'static str {
        match self {
            PaperSize::Letter => "Letter",
            PaperSize::A4 => "A4",
            PaperSize::Legal => "Legal",
            PaperSize::A3 => "A3",
        }
    }
    /// (width, height) in points, portrait.
    pub fn points(&self) -> (f32, f32) {
        match self {
            PaperSize::Letter => (612.0, 792.0),
            PaperSize::A4 => (595.0, 842.0),
            PaperSize::Legal => (612.0, 1008.0),
            PaperSize::A3 => (842.0, 1191.0),
        }
    }
    pub fn all() -> [PaperSize; 4] {
        [
            PaperSize::Letter,
            PaperSize::A4,
            PaperSize::Legal,
            PaperSize::A3,
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
    /// Match each page's own shape.
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PrintScale {
    FitToPage,
    ActualSize,
    Custom(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    Color,
    Grayscale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Duplex {
    OneSided,
    LongEdge,
    ShortEdge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageRange {
    All,
    Current(usize),
    /// Verbatim user text like "1-3, 5, 8-10" (1-based).
    Custom(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrintSettings {
    pub paper: PaperSize,
    pub orientation: Orientation,
    pub copies: u32,
    pub range: PageRange,
    pub scale: PrintScale,
    pub color: ColorMode,
    pub duplex: Duplex,
    pub include_annotations: bool,
}

impl Default for PrintSettings {
    fn default() -> Self {
        PrintSettings {
            paper: PaperSize::Letter,
            orientation: Orientation::Auto,
            copies: 1,
            range: PageRange::All,
            scale: PrintScale::FitToPage,
            color: ColorMode::Color,
            duplex: Duplex::OneSided,
            include_annotations: true,
        }
    }
}

impl PrintSettings {
    pub fn set_copies(&mut self, copies: u32) {
        self.copies = copies.clamp(1, 99);
    }

    /// Expand the range to zero-based page indexes in print
    /// order (duplicates removed, first occurrence wins).
    /// Errors are user-facing strings for the dialog.
    pub fn pages_to_print(&self, page_count: usize) -> Result<Vec<usize>, String> {
        if page_count == 0 {
            return Err("Document has no pages".into());
        }
        match &self.range {
            PageRange::All => Ok((0..page_count).collect()),
            PageRange::Current(page) => {
                if *page < page_count {
                    Ok(vec![*page])
                } else {
                    Err(format!("Current page {} is out of range", page + 1))
                }
            }
            PageRange::Custom(text) => parse_range(text, page_count),
        }
    }

    /// Printable area in points for a page, orientation applied.
    pub fn paper_points_for(&self, page_w: f32, page_h: f32) -> (f32, f32) {
        let (w, h) = self.paper.points();
        let landscape = match self.orientation {
            Orientation::Portrait => false,
            Orientation::Landscape => true,
            Orientation::Auto => page_w > page_h,
        };
        if landscape {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// Scale factor mapping page points to paper points,
    /// honoring the scale mode and a uniform margin.
    pub fn scale_for(&self, page_w: f32, page_h: f32, margin_pt: f32) -> f32 {
        let (paper_w, paper_h) = self.paper_points_for(page_w, page_h);
        match self.scale {
            PrintScale::ActualSize => 1.0,
            PrintScale::Custom(s) => s.clamp(0.1, 4.0),
            PrintScale::FitToPage => {
                if page_w <= 0.0 || page_h <= 0.0 {
                    return 1.0;
                }
                let avail_w = (paper_w - margin_pt * 2.0).max(10.0);
                let avail_h = (paper_h - margin_pt * 2.0).max(10.0);
                (avail_w / page_w).min(avail_h / page_h)
            }
        }
    }

    /// One-line summary for the dialog footer / status bar.
    pub fn summary(&self, page_count: usize) -> String {
        let pages = self
            .pages_to_print(page_count)
            .map(|p| p.len())
            .unwrap_or(0);
        let sheets = if self.duplex == Duplex::OneSided {
            pages
        } else {
            pages.div_ceil(2)
        } * self.copies as usize;
        format!(
            "{} page{} x {} cop{} on {} ({} sheet{})",
            pages,
            if pages == 1 { "" } else { "s" },
            self.copies,
            if self.copies == 1 { "y" } else { "ies" },
            self.paper.label(),
            sheets,
            if sheets == 1 { "" } else { "s" },
        )
    }
}

/// Parse "1-3, 5, 8-10" (1-based, inclusive) into zero-based
/// indexes. Reversed ranges ("5-2") print in reverse, like
/// Acrobat. Whitespace tolerant.
pub fn parse_range(text: &str, page_count: usize) -> Result<Vec<usize>, String> {
    if text.trim().is_empty() {
        return Err("Enter pages like 1-3, 5".into());
    }
    let mut pages: Vec<usize> = Vec::new();
    let push = |p: usize, pages: &mut Vec<usize>| {
        if !pages.contains(&p) {
            pages.push(p);
        }
    };
    for part in text.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("Empty item in page range \"{text}\""));
        }
        if let Some((a, b)) = part.split_once('-') {
            let a: usize = a
                .trim()
                .parse()
                .map_err(|_| format!("Bad page number \"{}\"", a.trim()))?;
            let b: usize = b
                .trim()
                .parse()
                .map_err(|_| format!("Bad page number \"{}\"", b.trim()))?;
            check_page(a, page_count)?;
            check_page(b, page_count)?;
            if a <= b {
                for p in a..=b {
                    push(p - 1, &mut pages);
                }
            } else {
                for p in (b..=a).rev() {
                    push(p - 1, &mut pages);
                }
            }
        } else {
            let p: usize = part
                .parse()
                .map_err(|_| format!("Bad page number \"{part}\""))?;
            check_page(p, page_count)?;
            push(p - 1, &mut pages);
        }
    }
    if pages.is_empty() {
        return Err("No pages selected".into());
    }
    Ok(pages)
}

fn check_page(page_1based: usize, page_count: usize) -> Result<(), String> {
    if page_1based < 1 || page_1based > page_count {
        Err(format!("Page {page_1based} is outside 1-{page_count}"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_parsing() {
        assert_eq!(parse_range("1-3,5", 10).unwrap(), vec![0, 1, 2, 4]);
        assert_eq!(parse_range(" 2 , 2 , 4-5 ", 10).unwrap(), vec![1, 3, 4]);
        assert_eq!(parse_range("5-3", 10).unwrap(), vec![4, 3, 2]);
        assert!(parse_range("", 10).is_err());
        assert!(parse_range("0", 10).is_err());
        assert!(parse_range("11", 10).is_err());
        assert!(parse_range("a-b", 10).is_err());
        assert!(parse_range("1,,2", 10).is_err());
    }

    #[test]
    fn settings_expansion_and_summary() {
        let mut s = PrintSettings::default();
        assert_eq!(s.pages_to_print(3).unwrap(), vec![0, 1, 2]);
        s.range = PageRange::Current(1);
        assert_eq!(s.pages_to_print(3).unwrap(), vec![1]);
        s.range = PageRange::All;
        s.set_copies(500);
        assert_eq!(s.copies, 99);
        s.set_copies(2);
        s.duplex = Duplex::LongEdge;
        assert_eq!(s.summary(3), "3 pages x 2 copies on Letter (4 sheets)");
    }

    #[test]
    fn paper_and_scale() {
        let s = PrintSettings::default();
        // Letter page on Letter paper, 36pt margins: fit < 1.
        let scale = s.scale_for(612.0, 792.0, 36.0);
        assert!(scale < 1.0 && scale > 0.85);
        // Landscape page auto-rotates the paper.
        assert_eq!(s.paper_points_for(792.0, 612.0), (792.0, 612.0));
        assert_eq!(PaperSize::A4.points(), (595.0, 842.0));
    }
}
