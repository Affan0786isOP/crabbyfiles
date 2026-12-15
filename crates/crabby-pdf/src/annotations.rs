//! Annotations model: highlights and sticky notes anchored to
//! a page + rectangle/point in PDF points (so they survive
//! zoom and rotation), persisted in a sidecar JSON file next
//! to the PDF (`report.pdf` -> `report.pdf.crabby.json`).
//!
//! Editor-lite honesty: P1 does not rewrite the PDF itself.
//! The sidecar is the source of truth, is human-readable, and
//! is designed so a later phase can bake annotations into the
//! PDF as real /Annots objects from the same model.

use std::path::{Path, PathBuf};

use crate::json::Json;

/// Rectangle in PDF points, origin top-left of the page
/// (display coordinates, y grows downward).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl PageRect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        PageRect {
            x,
            y,
            w: w.abs(),
            h: h.abs(),
        }
    }
    /// Normalized rect from two drag corners.
    pub fn from_corners(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        PageRect {
            x: x1.min(x2),
            y: y1.min(y2),
            w: (x2 - x1).abs(),
            h: (y2 - y1).abs(),
        }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
    fn to_json(&self) -> Json {
        Json::obj(vec![
            ("x", Json::Num(self.x as f64)),
            ("y", Json::Num(self.y as f64)),
            ("w", Json::Num(self.w as f64)),
            ("h", Json::Num(self.h as f64)),
        ])
    }
    fn from_json(v: &Json) -> Option<PageRect> {
        Some(PageRect::new(
            v.get("x")?.as_f64()? as f32,
            v.get("y")?.as_f64()? as f32,
            v.get("w")?.as_f64()? as f32,
            v.get("h")?.as_f64()? as f32,
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HighlightColor {
    Yellow,
    Green,
    Blue,
    Pink,
    Orange,
}

impl HighlightColor {
    pub fn name(&self) -> &'static str {
        match self {
            HighlightColor::Yellow => "yellow",
            HighlightColor::Green => "green",
            HighlightColor::Blue => "blue",
            HighlightColor::Pink => "pink",
            HighlightColor::Orange => "orange",
        }
    }
    pub fn parse(s: &str) -> HighlightColor {
        match s {
            "green" => HighlightColor::Green,
            "blue" => HighlightColor::Blue,
            "pink" => HighlightColor::Pink,
            "orange" => HighlightColor::Orange,
            _ => HighlightColor::Yellow,
        }
    }
    /// RGB for rendering (alpha applied by the painter).
    pub fn rgb(&self) -> (u8, u8, u8) {
        match self {
            HighlightColor::Yellow => (0xfa, 0xd9, 0x4d),
            HighlightColor::Green => (0x8f, 0xe3, 0x8a),
            HighlightColor::Blue => (0x8a, 0xc8, 0xf5),
            HighlightColor::Pink => (0xf5, 0xa8, 0xc8),
            HighlightColor::Orange => (0xf5, 0xb0, 0x6a),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AnnotationKind {
    Highlight {
        rects: Vec<PageRect>,
        color: HighlightColor,
    },
    Note {
        at: (f32, f32),
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub id: u64,
    /// Zero-based page index.
    pub page: usize,
    pub kind: AnnotationKind,
    /// Unix seconds when created (0 = unknown/imported).
    pub created_unix: u64,
    /// Selected text the highlight covers, when known.
    pub quote: Option<String>,
}

impl Annotation {
    pub fn is_highlight(&self) -> bool {
        matches!(self.kind, AnnotationKind::Highlight { .. })
    }
    /// Short label for the annotations sidebar.
    pub fn label(&self) -> String {
        match &self.kind {
            AnnotationKind::Highlight { .. } => match &self.quote {
                Some(q) if !q.trim().is_empty() => {
                    let q = q.trim();
                    if q.chars().count() > 48 {
                        format!("{}...", q.chars().take(48).collect::<String>())
                    } else {
                        q.to_string()
                    }
                }
                _ => "Highlight".into(),
            },
            AnnotationKind::Note { text, .. } => {
                let t = text.trim();
                if t.is_empty() {
                    "Note".into()
                } else if t.chars().count() > 48 {
                    format!("{}...", t.chars().take(48).collect::<String>())
                } else {
                    t.to_string()
                }
            }
        }
    }

    fn to_json(&self) -> Json {
        let mut pairs = vec![
            ("id", Json::Num(self.id as f64)),
            ("page", Json::Num(self.page as f64)),
            ("created_unix", Json::Num(self.created_unix as f64)),
        ];
        if let Some(q) = &self.quote {
            pairs.push(("quote", Json::Str(q.clone())));
        }
        match &self.kind {
            AnnotationKind::Highlight { rects, color } => {
                pairs.push(("kind", Json::Str("highlight".into())));
                pairs.push(("color", Json::Str(color.name().into())));
                pairs.push((
                    "rects",
                    Json::Arr(rects.iter().map(|r| r.to_json()).collect()),
                ));
            }
            AnnotationKind::Note { at, text } => {
                pairs.push(("kind", Json::Str("note".into())));
                pairs.push(("x", Json::Num(at.0 as f64)));
                pairs.push(("y", Json::Num(at.1 as f64)));
                pairs.push(("text", Json::Str(text.clone())));
            }
        }
        Json::obj(pairs)
    }

    fn from_json(v: &Json) -> Option<Annotation> {
        let id = v.get("id")?.as_u64()?;
        let page = v.get("page")?.as_u64()? as usize;
        let created_unix = v.get("created_unix").and_then(|n| n.as_u64()).unwrap_or(0);
        let quote = v
            .get("quote")
            .and_then(|q| q.as_str())
            .map(|s| s.to_string());
        let kind = match v.get("kind")?.as_str()? {
            "highlight" => {
                let rects = v
                    .get("rects")?
                    .as_arr()?
                    .iter()
                    .filter_map(PageRect::from_json)
                    .collect();
                let color = HighlightColor::parse(
                    v.get("color").and_then(|c| c.as_str()).unwrap_or("yellow"),
                );
                AnnotationKind::Highlight { rects, color }
            }
            "note" => AnnotationKind::Note {
                at: (v.get("x")?.as_f64()? as f32, v.get("y")?.as_f64()? as f32),
                text: v
                    .get("text")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_string(),
            },
            _ => return None,
        };
        Some(Annotation {
            id,
            page,
            kind,
            created_unix,
            quote,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnnotationStore {
    pub items: Vec<Annotation>,
    next_id: u64,
}

impl AnnotationStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn alloc_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn add_highlight(
        &mut self,
        page: usize,
        rects: Vec<PageRect>,
        color: HighlightColor,
        quote: Option<String>,
        created_unix: u64,
    ) -> u64 {
        let id = self.alloc_id();
        self.items.push(Annotation {
            id,
            page,
            kind: AnnotationKind::Highlight { rects, color },
            created_unix,
            quote,
        });
        id
    }

    pub fn add_note(
        &mut self,
        page: usize,
        at: (f32, f32),
        text: String,
        created_unix: u64,
    ) -> u64 {
        let id = self.alloc_id();
        self.items.push(Annotation {
            id,
            page,
            kind: AnnotationKind::Note { at, text },
            created_unix,
            quote: None,
        });
        id
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|a| a.id != id);
        self.items.len() != before
    }

    pub fn update_note_text(&mut self, id: u64, text: String) -> bool {
        for item in &mut self.items {
            if item.id == id {
                if let AnnotationKind::Note { text: t, .. } = &mut item.kind {
                    *t = text;
                    return true;
                }
                return false;
            }
        }
        false
    }

    pub fn for_page(&self, page: usize) -> Vec<&Annotation> {
        self.items.iter().filter(|a| a.page == page).collect()
    }

    /// Sidebar order: by page, then creation.
    pub fn sorted(&self) -> Vec<&Annotation> {
        let mut v: Vec<&Annotation> = self.items.iter().collect();
        v.sort_by_key(|a| (a.page, a.id));
        v
    }

    /// Drop annotations pointing past the document (e.g. the
    /// PDF was replaced by a shorter one). Returns drop count.
    pub fn prune_beyond(&mut self, page_count: usize) -> usize {
        let before = self.items.len();
        self.items.retain(|a| a.page < page_count);
        before - self.items.len()
    }

    pub fn to_json(&self, document_name: &str) -> Json {
        Json::obj(vec![
            ("app", Json::Str("crabby-pdf".into())),
            ("version", Json::Num(1.0)),
            ("document", Json::Str(document_name.into())),
            (
                "annotations",
                Json::Arr(self.items.iter().map(|a| a.to_json()).collect()),
            ),
        ])
    }

    pub fn from_json(v: &Json) -> AnnotationStore {
        let mut store = AnnotationStore::new();
        if let Some(arr) = v.get("annotations").and_then(|a| a.as_arr()) {
            for item in arr {
                if let Some(a) = Annotation::from_json(item) {
                    store.next_id = store.next_id.max(a.id);
                    store.items.push(a);
                }
            }
        }
        store
    }

    pub fn save(&self, sidecar: &Path, document_name: &str) -> std::io::Result<()> {
        std::fs::write(sidecar, self.to_json(document_name).to_pretty())
    }

    /// Load a sidecar; a missing file is an empty store, a
    /// corrupt file is an error the caller can surface (never
    /// silently discard someone's notes).
    pub fn load(sidecar: &Path) -> Result<AnnotationStore, String> {
        match std::fs::read_to_string(sidecar) {
            Ok(text) => {
                let json = Json::parse(&text).map_err(|e| e.to_string())?;
                Ok(Self::from_json(&json))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::new()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// `report.pdf` -> `report.pdf.crabby.json` (keeps the PDF name
/// visible in Explorer, sorts next to it, no hidden magic).
pub fn sidecar_path(pdf: &Path) -> PathBuf {
    let mut s = pdf.as_os_str().to_os_string();
    s.push(".crabby.json");
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_remove_and_page_filter() {
        let mut store = AnnotationStore::new();
        let h = store.add_highlight(
            0,
            vec![PageRect::new(56.0, 470.0, 500.0, 64.0)],
            HighlightColor::Yellow,
            Some("Highlighted passage".into()),
            100,
        );
        let n = store.add_note(1, (72.0, 100.0), "Check this".into(), 101);
        assert_ne!(h, n);
        assert_eq!(store.for_page(0).len(), 1);
        assert_eq!(store.for_page(1)[0].label(), "Check this");
        assert!(store.update_note_text(n, "Checked".into()));
        assert_eq!(store.for_page(1)[0].label(), "Checked");
        assert!(store.remove(h));
        assert!(!store.remove(h));
        assert_eq!(store.items.len(), 1);
    }

    #[test]
    fn json_round_trip() {
        let mut store = AnnotationStore::new();
        store.add_highlight(
            2,
            vec![
                PageRect::new(10.5, 20.25, 100.0, 12.0),
                PageRect::new(10.5, 36.0, 80.0, 12.0),
            ],
            HighlightColor::Blue,
            Some("quote \"with\" escapes\nand lines".into()),
            1_700_000_000,
        );
        store.add_note(0, (36.0, 48.0), "note text".into(), 1_700_000_100);
        let text = store.to_json("report.pdf").to_pretty();
        let parsed = Json::parse(&text).unwrap();
        let back = AnnotationStore::from_json(&parsed);
        assert_eq!(back.items, store.items);
        // Ids keep increasing after a load (no collision).
        let mut back = back;
        let id = back.add_note(0, (0.0, 0.0), "new".into(), 0);
        assert!(id > 2);
    }

    #[test]
    fn sidecar_save_load_and_prune() {
        let dir = std::env::temp_dir().join("crabby-pdf-test-annotations");
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("report.pdf");
        let sidecar = sidecar_path(&pdf);
        assert_eq!(
            sidecar.file_name().unwrap().to_string_lossy(),
            "report.pdf.crabby.json"
        );
        // Missing sidecar = empty store.
        let _ = std::fs::remove_file(&sidecar);
        assert!(AnnotationStore::load(&sidecar).unwrap().items.is_empty());

        let mut store = AnnotationStore::new();
        store.add_note(9, (1.0, 2.0), "past the end".into(), 0);
        store.add_note(1, (1.0, 2.0), "kept".into(), 0);
        store.save(&sidecar, "report.pdf").unwrap();
        let mut loaded = AnnotationStore::load(&sidecar).unwrap();
        assert_eq!(loaded.items.len(), 2);
        assert_eq!(loaded.prune_beyond(3), 1);
        assert_eq!(loaded.items[0].label(), "kept");
        std::fs::remove_file(&sidecar).ok();
    }

    #[test]
    fn rect_from_drag_corners() {
        let r = PageRect::from_corners(100.0, 80.0, 40.0, 20.0);
        assert_eq!(r, PageRect::new(40.0, 20.0, 60.0, 60.0));
        assert!(r.contains(50.0, 50.0));
        assert!(!r.contains(10.0, 50.0));
    }
}
