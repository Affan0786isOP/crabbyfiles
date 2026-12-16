//! Crabby Image Viewer — standalone photo viewer on the Crabby UI
//! engine (own platform/render/text/theme crates; pure Rust, no
//! frameworks, no webview).
//!
//! Open a photo and its whole folder becomes the gallery: filmstrip
//! + grid, wheel zoom to cursor, drag pan, double-click fit/100%,
//! rotate, animated GIF playback, EXIF info panel, slideshow,
//! drag-and-drop and clipboard paste.
//!
//! Usage:
//!   crabby-image-viewer [photo-or-folder ...]
//!   crabby-image-viewer --demo
//!   crabby-image-viewer --info photo.jpg     (print EXIF, exit)
//!   crabby-image-viewer --list folder        (print gallery, exit)
//!
//! Headless screenshot QA (same pattern as crabby-shell):
//!   CRABBY_IMAGE_RENDER=/path/out.ppm CRABBY_IMAGE_VIEW=viewer|gallery|exif|zoom
//!   CRABBY_IMAGE_THEME=light|dark|glass (or --theme)
//!   crabby-image-viewer --demo --render out.ppm --view exif

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crabby_image_viewer::edit::{
    auto_enhance, AspectPreset, CropRect, EditHistory, EditStack, ExportFormat, Histogram,
};
use crabby_image_viewer::filters::{apply_filter, render_export, Filter, Resample};
use crabby_image_viewer::library::{AlbumKind, PhotoEntry, PhotoLibrary};
use crabby_image_viewer::{
    apply_orientation, blit_fit, blit_transformed, fit_scale, format_name, human_bytes,
    parse_exif_fields, parse_orientation, scan_gallery, synthetic_photo, Rotation, ViewTransform,
};
use crabby_suite_ui::chrome as suite;
use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key, MouseButton, WindowConfig};
use render::gif::{decode_gif_animation, GifAnimation};
use render::{decode_image, Framebuffer, Image, Painter};
use ui::{Theme, ThemeKind};

const ACCENT: Color = Color::rgb(0xf0, 0x64, 0x23);
/// Density-scaled (was const 54.0 at 100%).
fn top_h() -> f32 {
    54.0 / 56.0 * crabby_suite_ui::density_metrics().title_h
}
const FILM_H: f32 = 86.0;
/// Density-scaled (was const 28.0 at 100%).
fn status_h() -> f32 {
    28.0 / 32.0 * crabby_suite_ui::density_metrics().status_h
}
const INFO_W: f32 = 308.0;
const EDIT_W: f32 = 330.0;

// ---------- text (same pattern as crabby-shell) ----------
struct Text {
    font: Option<Font>,
    cache: RefCell<HashMap<(char, u32), (AlphaBitmap, f32)>>,
}
impl Text {
    fn load() -> Self {
        // Shared density/scale/text settings (Shell/Explorer
        // Settings) drive this app's text, buttons and rows.
        static DENSITY_ONCE: std::sync::Once = std::sync::Once::new();
        DENSITY_ONCE.call_once(|| {
            crabby_suite_ui::load_and_publish_density();
        });
        Self {
            font: crabby_text::load_ui_font(),
            cache: RefCell::new(HashMap::new()),
        }
    }
    fn width(&self, s: &str, size: f32) -> f32 {
        let size = size * crabby_suite_ui::current_density().text();
        self.font
            .as_ref()
            .map(|f| f.measure(s, size))
            .unwrap_or(s.len() as f32 * size * 0.55)
    }
    fn draw(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
        let size = size * crabby_suite_ui::current_density().text();
        let Some(font) = &self.font else { return };
        let k = p.scale();
        let ds = size * k;
        let mut pen = x;
        for ch in s.chars() {
            let key = (ch, (ds * 16.0).round() as u32);
            let mut cache = self.cache.borrow_mut();
            if !cache.contains_key(&key) {
                let gid = font.glyph_id(ch);
                let adv = font.advance(gid) * size / font.units_per_em() as f32;
                cache.insert(key, (font.rasterize(gid, ds), adv));
            }
            let (bmp, adv) = &cache[&key];
            let adv = *adv;
            p.glyph_at(
                bmp,
                pen + bmp.left as f32 / k,
                baseline - bmp.top as f32 / k,
                color,
            );
            drop(cache);
            pen += adv;
        }
    }
    fn fit(&self, s: &str, size: f32, max: f32) -> String {
        if self.width(s, size) <= max {
            return s.into();
        }
        let mut out = String::new();
        for ch in s.chars() {
            if self.width(&out, size) + self.width("…", size) > max {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    }
    fn centered(&self, p: &mut Painter, s: &str, r: Rect, size: f32, color: Color) {
        let label = self.fit(s, size, r.width() - 10.0);
        self.draw(
            p,
            &label,
            r.center().x - self.width(&label, size) / 2.0,
            r.center().y + size * 0.36,
            size,
            color,
        );
    }
}

// ---------- model ----------
#[derive(Clone)]
struct Item {
    name: String,
    path: Option<PathBuf>,
    demo: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Gallery,
    Albums,
    Edit,
    Prev,
    Next,
    ZoomOut,
    ZoomLabel,
    ZoomIn,
    Fit,
    Actual,
    Rotate,
    Info,
    Slideshow,
    Theme,
}

struct App {
    theme: Theme,
    items: Vec<Item>,
    index: usize,
    image: Option<Image>,
    anim: Option<GifAnimation>,
    frame: usize,
    frame_deadline: Instant,
    fields: Vec<(String, String)>,
    error: Option<String>,
    transform: ViewTransform,
    fit_mode: bool,
    fit_pending: bool,
    grid: bool,
    grid_scroll: f32,
    info: bool,
    edit_open: bool,
    albums_open: bool,
    compare_before: bool,
    history: EditHistory,
    /// Spatial filter applied after the edit stack (preview +
    /// export share it via `filters::render_export`).
    filter: Filter,
    export_format: ExportFormat,
    /// Long-edge cap for export; 0 = full size.
    export_max_dim: u32,
    resample: Resample,
    /// Keyboard-focused slider row in the Edit panel (Tab).
    edit_focus: usize,
    preview_cache: Option<(usize, EditStack, Filter, Image)>,
    album_filter: Option<Vec<usize>>,
    album_title: String,
    edit_drag: Option<(usize, EditStack)>,
    chrome: bool,
    slideshow: bool,
    slide_deadline: Instant,
    hover: Point,
    drag: Option<(Point, Point)>, // start point, start pan
    dragged: bool,
    last_click: Option<(Instant, Point)>,
    thumbs: HashMap<usize, Option<Image>>,
    status: String,
    last_vp: Rect,
}

impl App {
    fn new(theme: Theme) -> Self {
        Self {
            theme,
            items: Vec::new(),
            index: 0,
            image: None,
            anim: None,
            frame: 0,
            frame_deadline: Instant::now(),
            fields: Vec::new(),
            error: None,
            transform: ViewTransform::default(),
            fit_mode: true,
            fit_pending: true,
            grid: false,
            grid_scroll: 0.0,
            info: false,
            edit_open: false,
            albums_open: false,
            compare_before: false,
            history: EditHistory::default(),
            filter: Filter::None,
            export_format: ExportFormat::Ppm,
            export_max_dim: 0,
            resample: Resample::Bicubic,
            edit_focus: 0,
            preview_cache: None,
            album_filter: None,
            album_title: String::new(),
            edit_drag: None,
            chrome: true,
            slideshow: false,
            slide_deadline: Instant::now(),
            hover: Point::new(-100.0, -100.0),
            drag: None,
            dragged: false,
            last_click: None,
            thumbs: HashMap::new(),
            status: String::new(),
            last_vp: Rect::new(0.0, top_h(), 1180.0, 600.0),
        }
    }

    fn open_paths(&mut self, paths: Vec<PathBuf>, index: usize) {
        self.items = paths
            .into_iter()
            .map(|p| Item {
                name: p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.display().to_string()),
                path: Some(p),
                demo: None,
            })
            .collect();
        self.index = index.min(self.items.len().saturating_sub(1));
        self.thumbs.clear();
        self.grid = false;
        self.load_current();
    }

    fn open_demo(&mut self) {
        let names = [
            "dusk-coast.jpg",
            "alpine-noon.jpg",
            "crab-sunset.jpg",
            "lagoon.jpg",
            "desert-road.jpg",
            "overcast-peak.jpg",
        ];
        self.items = names
            .iter()
            .enumerate()
            .map(|(i, n)| Item {
                name: n.to_string(),
                path: None,
                demo: Some(i as u32),
            })
            .collect();
        self.index = 2;
        self.thumbs.clear();
        self.load_current();
    }

    fn current(&self) -> Option<&Item> {
        self.items.get(self.index)
    }

    fn load_current(&mut self) {
        self.image = None;
        self.anim = None;
        self.frame = 0;
        self.fields.clear();
        self.error = None;
        self.history = EditHistory::default();
        self.filter = Filter::None;
        self.preview_cache = None;
        self.compare_before = false;
        self.transform = ViewTransform::default();
        self.fit_mode = true;
        self.fit_pending = true;
        let Some(item) = self.current().cloned() else {
            return;
        };
        if let Some(seed) = item.demo {
            let img = synthetic_photo(seed, 1600, 1067);
            self.fields = vec![
                ("Camera make".into(), "CrabbyCam".into()),
                ("Camera model".into(), "CC-1".into()),
                ("Lens".into(), "35mm f/1.8".into()),
                ("Shutter".into(), "1/250 s".into()),
                ("Aperture".into(), "f/2.8".into()),
                ("ISO".into(), "400".into()),
                ("Focal length".into(), "35 mm".into()),
                ("Taken".into(), "2026:12:15 16:29:22".into()),
                ("GPS".into(), "40.625900, -75.370500".into()),
            ];
            self.image = Some(img);
            return;
        }
        let Some(path) = &item.path else { return };
        // Non-destructive edits persist in a sidecar next to the
        // original; loading never modifies the photo itself.
        let sidecar = format!("{}.crabbyedit", path.display());
        if let Ok(text) = std::fs::read_to_string(&sidecar) {
            if let Some(stack) = EditStack::from_sidecar(&text) {
                if !stack.is_identity() {
                    self.history = EditHistory::new(stack);
                    self.status = "Edits loaded from sidecar".into();
                }
            }
        }
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                self.error = Some(format!("Could not read {}: {e}", item.name));
                return;
            }
        };
        self.fields = parse_exif_fields(&data);
        // File facts first in the panel, EXIF after.
        let mut head = vec![
            ("Format".to_string(), format_name(&data).to_string()),
            ("File size".to_string(), human_bytes(data.len() as u64)),
        ];
        if let Ok(meta) = std::fs::metadata(path) {
            if let Ok(m) = meta.modified() {
                head.push(("Modified".into(), format_system_time(m)));
            }
        }
        head.extend(self.fields.drain(..));
        self.fields = head;
        if data.starts_with(b"GIF8") {
            match decode_gif_animation(&data) {
                Ok(anim) if anim.frames.len() > 1 => {
                    self.frame_deadline = Instant::now()
                        + Duration::from_millis(anim.frames[0].delay_ms.max(20) as u64);
                    self.image = Some(anim.frames[0].image.clone());
                    self.anim = Some(anim);
                    return;
                }
                _ => {}
            }
        }
        match decode_image(&data) {
            Ok(img) => {
                // Honour EXIF orientation: cameras store the
                // sensor frame + a tag, so without this most
                // portrait phone photos display sideways. The
                // file is never rewritten.
                let img = match parse_orientation(&data) {
                    Some(o) if o != 1 => apply_orientation(img, o),
                    _ => img,
                };
                self.image = Some(img);
            }
            Err(e) => {
                self.error = Some(format!(
                    "Could not decode {} ({e}). Supported: PNG, JPEG, GIF, WebP, BMP, PPM/PGM.",
                    item.name
                ))
            }
        }
    }

    fn goto(&mut self, index: usize) {
        if index < self.items.len() && index != self.index {
            self.index = index;
            self.load_current();
        }
    }
    fn step(&mut self, delta: i32) {
        if self.items.len() < 2 {
            return;
        }
        let n = self.items.len() as i32;
        let next = (self.index as i32 + delta).rem_euclid(n) as usize;
        self.goto(next);
        self.slide_deadline = Instant::now() + Duration::from_secs(3);
    }

    fn thumb(&mut self, i: usize) -> Option<&Image> {
        if !self.thumbs.contains_key(&i) {
            if self.thumbs.len() > 160 {
                self.thumbs.clear();
            }
            let thumb = self.items.get(i).and_then(|item| {
                if let Some(seed) = item.demo {
                    Some(synthetic_photo(seed, 384, 256))
                } else {
                    let data = std::fs::read(item.path.as_ref()?).ok()?;
                    decode_image(&data).ok().map(|img| {
                        let img = match parse_orientation(&data) {
                            Some(o) if o != 1 => apply_orientation(img, o),
                            _ => img,
                        };
                        img.thumbnail(256, 192)
                    })
                }
            });
            self.thumbs.insert(i, thumb);
        }
        self.thumbs.get(&i).and_then(|t| t.as_ref())
    }

    fn apply_fit(&mut self, vp: Rect) {
        if let Some(img) = &self.image {
            let rotation = self.transform.rotation;
            self.transform = ViewTransform::fit(vp, img.width, img.height, rotation);
        }
        self.fit_pending = false;
    }

    fn zoom_by(&mut self, vp: Rect, anchor: Point, factor: f32) {
        if let Some(img) = &self.image {
            let (w, h) = (img.width, img.height);
            self.transform.zoom_at(vp, w, h, anchor, factor);
            self.fit_mode = false;
        }
    }

    fn do_action(&mut self, action: Action, vp: Rect) {
        let center = vp.center();
        match action {
            Action::Gallery => {
                self.grid = !self.grid;
                self.albums_open = false;
                if self.grid {
                    self.album_filter = None;
                    self.album_title.clear();
                }
                self.grid_scroll = 0.0;
            }
            Action::Albums => {
                self.albums_open = !self.albums_open;
                if self.albums_open {
                    self.grid = false;
                }
            }
            Action::Edit => {
                self.edit_open = !self.edit_open;
                if self.edit_open {
                    self.info = false;
                    self.grid = false;
                    self.albums_open = false;
                }
            }
            Action::Prev => self.step(-1),
            Action::Next => self.step(1),
            Action::ZoomOut => self.zoom_by(vp, center, 1.0 / 1.25),
            Action::ZoomIn => self.zoom_by(vp, center, 1.25),
            Action::ZoomLabel | Action::Fit => {
                self.fit_mode = true;
                self.fit_pending = true;
            }
            Action::Actual => {
                if let Some(img) = &self.image {
                    let (w, h) = (img.width, img.height);
                    self.transform.set_scale_at(vp, w, h, center, 1.0);
                    self.fit_mode = false;
                }
            }
            Action::Rotate => {
                self.transform.rotation = self.transform.rotation.turned();
                if self.fit_mode {
                    self.fit_pending = true;
                } else if let Some(img) = &self.image {
                    let (w, h) = (img.width, img.height);
                    self.transform.clamp_pan(vp, w, h);
                }
            }
            Action::Info => {
                self.info = !self.info;
                if self.info {
                    self.edit_open = false;
                }
            }
            Action::Slideshow => {
                self.slideshow = !self.slideshow;
                self.slide_deadline = Instant::now() + Duration::from_secs(3);
                self.status = if self.slideshow {
                    "Slideshow playing (Space to pause)".into()
                } else {
                    "Slideshow paused".into()
                };
            }
            Action::Theme => {
                self.theme = match self.theme.kind {
                    ThemeKind::Glass => suite::theme_for(ThemeKind::Dark),
                    ThemeKind::Dark => suite::theme_for(ThemeKind::Light),
                    ThemeKind::Light => suite::theme_for(ThemeKind::Glass),
                };
            }
        }
    }

    fn tick(&mut self) -> bool {
        let mut dirty = false;
        if let Some(anim) = &self.anim {
            if Instant::now() >= self.frame_deadline && anim.frames.len() > 1 {
                self.frame = (self.frame + 1) % anim.frames.len();
                let frame = &anim.frames[self.frame];
                self.image = Some(frame.image.clone());
                self.frame_deadline =
                    Instant::now() + Duration::from_millis(frame.delay_ms.max(20) as u64);
                dirty = true;
            }
        }
        if self.slideshow && self.items.len() > 1 && Instant::now() >= self.slide_deadline {
            self.step(1);
            dirty = true;
        }
        dirty
    }
}

impl App {
    /// Build the photo-library model over the current items.
    /// Returns the library plus item-index per photo id order.
    /// Demo items carry labeled demo folders/ratings/tags; real
    /// items use their folder and file mtime.
    fn photo_library(&self) -> (PhotoLibrary, Vec<usize>) {
        let mut lib = PhotoLibrary::new();
        let mut index_of = Vec::new();
        let demo_folders = ["Coast", "Alps", "Coast", "Lagoon", "Desert", "Alps"];
        let demo_ratings = [5u8, 4, 5, 3, 4, 2];
        for (i, item) in self.items.iter().enumerate() {
            let (path, taken) = if let Some(seed) = item.demo {
                let folder = demo_folders[(seed as usize) % demo_folders.len()];
                // Spread demo shots over recent months (fixed dates).
                let taken = 1_767_225_600i64 - (seed as i64) * 2_592_000;
                (
                    PathBuf::from(format!("/demo/{folder}/{}", item.name)),
                    taken,
                )
            } else if let Some(path) = &item.path {
                let taken = std::fs::metadata(path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                (path.clone(), taken)
            } else {
                (PathBuf::from(&item.name), 0)
            };
            let mut entry = PhotoEntry::new(path, taken);
            if item.demo.is_some() {
                entry.rating = demo_ratings[i % demo_ratings.len()];
                entry.favorite = entry.rating >= 5;
                entry.tags = vec![demo_folders[i % demo_folders.len()].to_ascii_lowercase()];
                entry.width = 1600;
                entry.height = 1067;
                entry.size_bytes = 2_800_000 + (i as u64) * 430_000;
            }
            let id = lib.insert(entry);
            if index_of.len() < id as usize {
                index_of.resize(id as usize, i);
            }
            index_of[(id - 1) as usize] = i;
        }
        (lib, index_of)
    }

    fn display_indices(&self) -> Vec<usize> {
        match &self.album_filter {
            Some(filter) => filter.clone(),
            None => (0..self.items.len()).collect(),
        }
    }

    /// Edited preview, rendered from a downscaled source and cached
    /// per (item, stack) so slider drags stay fluid.
    fn edited_preview(&mut self) -> Option<Image> {
        let stack = self.history.current();
        if let Some((idx, cached_stack, cached_filter, img)) = &self.preview_cache {
            if *idx == self.index && *cached_stack == stack && *cached_filter == self.filter {
                return Some(img.clone());
            }
        }
        let src = self.image.as_ref()?;
        let small = if src.width > 960 {
            let h = (src.height as f32 * 960.0 / src.width as f32)
                .round()
                .max(1.0) as u32;
            src.scale_bilinear(960, h)
        } else {
            src.clone()
        };
        let rendered = apply_filter(&stack.render(&small), self.filter);
        self.preview_cache = Some((self.index, stack, self.filter, rendered.clone()));
        Some(rendered)
    }

    /// Export through the real pipeline (edit stack -> filter ->
    /// resize-to-fit -> encode) next to the original (demo:
    /// current directory) and persist the sidecar. Formats are
    /// PPM/BMP only: there is no JPEG/PNG encoder in the engine,
    /// and the panel says so instead of faking one.
    fn export_edited(&mut self) {
        let Some(src) = self.image.clone() else {
            self.status = "Nothing to export".into();
            return;
        };
        let stack = self.history.current();
        let (bytes, out_w, out_h) = render_export(
            &stack,
            &src,
            self.filter,
            self.export_max_dim,
            self.resample,
            self.export_format,
        );
        let item = self.current().cloned();
        let out_path = match item.as_ref().and_then(|i| i.path.clone()) {
            Some(path) => {
                let stem = path
                    .file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "photo".into());
                path.with_file_name(format!("{stem}-edited.{}", self.export_format.extension()))
            }
            None => PathBuf::from(format!(
                "crabby-edited-demo.{}",
                self.export_format.extension()
            )),
        };
        match std::fs::write(&out_path, bytes) {
            Ok(()) => {
                if let Some(path) = item.as_ref().and_then(|i| i.path.clone()) {
                    let sidecar = format!("{}.crabbyedit", path.display());
                    let _ = std::fs::write(&sidecar, stack.to_sidecar());
                }
                self.status = format!(
                    "Exported {out_w}x{out_h} {} (filter: {}) to {}",
                    self.export_format.extension().to_uppercase(),
                    self.filter.label(),
                    out_path.display()
                );
            }
            Err(e) => self.status = format!("Export failed: {e}"),
        }
    }
}

fn right_w(app: &App) -> f32 {
    if app.edit_open {
        EDIT_W
    } else if app.info {
        INFO_W
    } else {
        0.0
    }
}

fn format_system_time(t: SystemTime) -> String {
    let secs = t
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // Civil-from-days (Howard Hinnant's algorithm), UTC.
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        tod / 3600,
        (tod % 3600) / 60
    )
}

// ---------- layout ----------
fn viewport(app: &App, w: f32, h: f32) -> Rect {
    if !app.chrome {
        return Rect::new(0.0, 0.0, (w - right_w(app)).max(50.0), h);
    }
    let film = if app.items.len() > 1 && !app.albums_open {
        FILM_H
    } else {
        0.0
    };
    let info = right_w(app);
    Rect::new(
        0.0,
        top_h(),
        (w - info).max(50.0),
        (h - top_h() - film - status_h()).max(50.0),
    )
}

fn toolbar(app: &App, w: f32) -> Vec<(Rect, Action, String)> {
    let zoom = if app.image.is_some() {
        format!("{}%", (app.transform.scale * 100.0).round() as i64)
    } else {
        "--".into()
    };
    let defs: [(Action, String, f32); 14] = [
        (Action::Gallery, "Gallery".into(), 68.0),
        (Action::Albums, "Albums".into(), 66.0),
        (Action::Edit, "Edit".into(), 48.0),
        (Action::Prev, "‹".into(), 36.0),
        (Action::Next, "›".into(), 36.0),
        (Action::ZoomOut, "-".into(), 36.0),
        (Action::ZoomLabel, zoom, 62.0),
        (Action::ZoomIn, "+".into(), 36.0),
        (Action::Fit, "Fit".into(), 44.0),
        (Action::Actual, "1:1".into(), 44.0),
        (Action::Rotate, "Rotate".into(), 64.0),
        (Action::Info, "Info".into(), 52.0),
        (
            Action::Slideshow,
            if app.slideshow {
                "Pause".into()
            } else {
                "Play".into()
            },
            56.0,
        ),
        (Action::Theme, "Theme".into(), 62.0),
    ];
    let total: f32 = defs.iter().map(|d| d.2 + 6.0).sum();
    let mut x = w - total - 8.0;
    defs.into_iter()
        .map(|(action, label, bw)| {
            let r = Rect::new(x, 10.0, bw, 34.0);
            x += bw + 6.0;
            (r, action, label)
        })
        .collect()
}

fn filmstrip_rects(app: &App, w: f32, h: f32) -> Vec<(usize, Rect)> {
    if app.items.len() < 2 || app.grid || app.albums_open || !app.chrome {
        return Vec::new();
    }
    let cell_w = 104.0;
    let visible = ((w - 24.0) / cell_w).floor().max(1.0) as usize;
    let start = app
        .index
        .saturating_sub(visible / 2)
        .min(app.items.len().saturating_sub(visible));
    let y = h - status_h() - FILM_H + 8.0;
    (start..(start + visible).min(app.items.len()))
        .enumerate()
        .map(|(slot, i)| {
            (
                i,
                Rect::new(12.0 + slot as f32 * cell_w, y, cell_w - 8.0, FILM_H - 16.0),
            )
        })
        .collect()
}

const GRID_CELL_W: f32 = 192.0;
const GRID_CELL_H: f32 = 164.0;
fn grid_cols(w: f32) -> usize {
    (((w - 32.0) / GRID_CELL_W).floor() as usize).max(1)
}
fn grid_cell(app: &App, w: f32, i: usize) -> Rect {
    let cols = grid_cols(w);
    let header = if app.album_title.is_empty() {
        0.0
    } else {
        44.0
    };
    Rect::new(
        16.0 + (i % cols) as f32 * GRID_CELL_W,
        top_h() + 14.0 + header + (i / cols) as f32 * GRID_CELL_H - app.grid_scroll,
        GRID_CELL_W - 12.0,
        GRID_CELL_H - 12.0,
    )
}

// ---------- drawing ----------
fn draw(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let vp = viewport(app, w, h);
    app.last_vp = vp;
    if app.fit_pending || (app.fit_mode && !app.grid) {
        // Fit is recomputed on resize too: cheap and always correct.
        if app.fit_pending {
            app.apply_fit(vp);
        } else if let Some(img) = &app.image {
            let want = fit_scale(vp, img.width, img.height, app.transform.rotation);
            if (want - app.transform.scale).abs() > 0.0001 {
                app.apply_fit(vp);
            }
        }
    }
    let theme = app.theme;
    {
        let mut p = Painter::new(fb);
        p.set_scale(scale);
        if theme.is_glass() {
            p.rounded_rect_gradient(
                Rect::new(0.0, 0.0, w, h),
                0.0,
                Color::rgb(0x1e, 0x3a, 0x5f),
                Color::rgb(0x12, 0x22, 0x38),
            );
        } else {
            p.fill_rect(Rect::new(0.0, 0.0, w, h), theme.background);
        }
    }
    if app.albums_open {
        draw_albums(app, text, fb, w, h, scale);
    } else if app.grid {
        draw_grid(app, text, fb, w, h, scale);
    } else {
        draw_canvas(app, text, fb, vp, scale);
    }
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    if app.edit_open {
        draw_edit_panel(app, text, &mut p, w, h);
    } else if app.info {
        draw_info(app, text, &mut p, w, h);
    }
    if app.chrome {
        draw_toolbar(app, text, &mut p, w);
        draw_status(app, text, &mut p, w, h);
    }
    drop(p);
    if app.chrome {
        draw_filmstrip(app, text, fb, w, h, scale);
    }
}

fn draw_toolbar(app: &App, text: &Text, p: &mut Painter, w: f32) {
    let theme = app.theme;
    // Navy OS chrome band in every theme (suite identity), accent
    // hairline under it; toolbar click rects unchanged.
    let pal = suite::palette(theme.kind);
    let bar = Rect::new(0.0, 0.0, w, top_h());
    let (top, bottom) = if theme.is_glass() {
        (Color::rgb(0x1b, 0x3a, 0x5f), Color::rgb(0x0b, 0x1c, 0x30))
    } else {
        (pal.chrome_top, pal.chrome_bottom)
    };
    p.rounded_rect_gradient(bar, 0.0, top, bottom);
    p.fill_rect(Rect::new(0.0, 0.0, w, 1.0), Color::WHITE.with_alpha(36));
    p.fill_rect(
        Rect::new(0.0, top_h() - 1.0, w, 1.0),
        suite::CRAB.with_alpha(210),
    );
    // Gradient crab app tile (drawn mark, never a letter/emoji).
    let tile = Rect::new(12.0, top_h() / 2.0 - 16.0, 32.0, 32.0);
    p.rounded_rect_gradient(tile, 9.0, pal.accent_top, pal.accent);
    p.border(tile, 9.0, 1.0, Color::WHITE.with_alpha(80));
    suite::crab_mark(
        &mut *p,
        Point::new(tile.center().x, tile.center().y + 1.0),
        9.0,
        Color::WHITE,
    );
    let buttons = toolbar(app, w);
    let title_max = buttons.first().map(|b| b.0.x()).unwrap_or(w) - 60.0;
    let title = app
        .current()
        .map(|i| i.name.clone())
        .unwrap_or_else(|| "Crabby Image Viewer".into());
    let title = text.fit(&title, 16.0, title_max.max(40.0));
    text.draw(p, &title, 54.0, top_h() / 2.0 + 6.0, 16.0, pal.on_chrome);
    for (r, action, label) in buttons {
        let active = match action {
            Action::Gallery => app.grid,
            Action::Albums => app.albums_open,
            Action::Edit => app.edit_open,
            Action::Info => app.info,
            Action::Slideshow => app.slideshow,
            Action::Fit => app.fit_mode,
            _ => false,
        };
        let hov = r.contains(app.hover);
        let style = if active {
            suite::Btn::Accent
        } else {
            suite::Btn::Normal
        };
        suite::button_surface(
            p,
            r,
            style,
            &suite::palette(theme.kind),
            suite::BtnState {
                hover: hov,
                ..Default::default()
            },
        );
        text.centered(
            p,
            &label,
            r,
            14.0,
            if active { Color::WHITE } else { theme.text },
        );
    }
}

fn draw_canvas(app: &mut App, text: &Text, fb: &mut Framebuffer, vp: Rect, scale: f32) {
    let mut p_owned = Painter::new(fb);
    p_owned.set_scale(scale);
    let p = &mut p_owned;
    // Photo canvas: near-black in every theme, like Photos/Lightroom.
    p.fill_rect(vp, Color::rgb(0x10, 0x10, 0x13));
    if app.items.is_empty() {
        draw_empty(app, text, p, vp);
        return;
    }
    if let Some(err) = &app.error {
        let card = Rect::new(vp.center().x - 300.0, vp.center().y - 70.0, 600.0, 140.0);
        p.rounded_rect(card, 14.0, Color::rgb(0x2b, 0x2b, 0x30));
        p.border(card, 14.0, 1.0, Color::WHITE.with_alpha(50));
        text.centered(
            p,
            "Could not open this image",
            Rect::new(card.x(), card.y() + 18.0, card.width(), 30.0),
            18.0,
            Color::WHITE,
        );
        let msg = text.fit(err, 13.0, card.width() - 40.0);
        text.centered(
            p,
            &msg,
            Rect::new(card.x(), card.y() + 58.0, card.width(), 24.0),
            13.0,
            Color::WHITE.with_alpha(180),
        );
        text.centered(
            p,
            "Use ‹ › to move to another image in the folder",
            Rect::new(card.x(), card.y() + 92.0, card.width(), 24.0),
            13.0,
            Color::WHITE.with_alpha(140),
        );
        return;
    }
    if app.edit_open {
        // Editor canvas: fit the rendered preview (or the original
        // while comparing), with rule-of-thirds guides.
        let shown = if app.compare_before {
            app.image.clone()
        } else {
            app.edited_preview()
        };
        if let Some(img) = shown {
            let area = vp.inset(28.0, 24.0, 28.0, 24.0);
            let scale_fit = fit_scale(area, img.width, img.height, Rotation::Deg0);
            let dw = img.width as f32 * scale_fit;
            let dh = img.height as f32 * scale_fit;
            let rect = Rect::new(
                area.center().x - dw / 2.0,
                area.center().y - dh / 2.0,
                dw,
                dh,
            );
            drop(p_owned);
            blit_fit(fb, &img, rect, scale, false);
            let mut p2 = Painter::new(fb);
            p2.set_scale(scale);
            p2.border(rect, 2.0, 1.5, ACCENT.with_alpha(200));
            for i in 1..3 {
                let gx = rect.x() + rect.width() * i as f32 / 3.0;
                let gy = rect.y() + rect.height() * i as f32 / 3.0;
                p2.line(
                    Point::new(gx, rect.y()),
                    Point::new(gx, rect.bottom()),
                    1.0,
                    Color::WHITE.with_alpha(70),
                );
                p2.line(
                    Point::new(rect.x(), gy),
                    Point::new(rect.right(), gy),
                    1.0,
                    Color::WHITE.with_alpha(70),
                );
            }
            let label = if app.compare_before {
                "BEFORE"
            } else {
                "AFTER"
            };
            let pill = Rect::new(rect.x() + 12.0, rect.y() + 12.0, 74.0, 26.0);
            p2.rounded_rect(pill, 13.0, Color::BLACK.with_alpha(165));
            text.centered(&mut p2, label, pill, 12.0, Color::WHITE);
        }
        return;
    }
    let Some(img) = app.image.clone() else { return };
    let rect = app.transform.display_rect(vp, img.width, img.height);
    // Checkerboard under transparency, only where the image lands.
    if let Some(clip) = rect.intersect(vp) {
        let sq = 12.0;
        let mut y = (clip.top() / sq).floor() * sq;
        while y < clip.bottom() {
            let mut x = (clip.left() / sq).floor() * sq;
            while x < clip.right() {
                let dark = (((x / sq) as i32 + (y / sq) as i32) % 2 + 2) % 2 == 0;
                let cell = Rect::new(x, y, sq, sq);
                if let Some(c) = cell.intersect(clip) {
                    p.fill_rect(
                        c,
                        if dark {
                            Color::rgb(0x2a, 0x2a, 0x2e)
                        } else {
                            Color::rgb(0x3a, 0x3a, 0x40)
                        },
                    );
                }
                x += sq;
            }
            y += sq;
        }
    }
    drop(p_owned);
    blit_transformed(fb, &img, vp, &app.transform, scale);
    let mut p_owned = Painter::new(fb);
    p_owned.set_scale(scale);
    let p = &mut p_owned;
    if !app.chrome {
        // Immersive hint pill.
        let hint = "F or Esc to show controls";
        let hw = text.width(hint, 12.0) + 24.0;
        let pill = Rect::new(vp.right() - hw - 14.0, vp.bottom() - 40.0, hw, 28.0);
        p.rounded_rect(pill, 14.0, Color::BLACK.with_alpha(150));
        text.centered(p, hint, pill, 12.0, Color::WHITE.with_alpha(210));
    }
}

fn draw_empty(app: &App, text: &Text, p: &mut Painter, vp: Rect) {
    let c = vp.center();
    p.circle(Point::new(c.x, c.y - 90.0), 44.0, ACCENT);
    p.circle(Point::new(c.x - 16.0, c.y - 104.0), 10.0, Color::WHITE);
    p.circle(Point::new(c.x + 16.0, c.y - 104.0), 10.0, Color::WHITE);
    p.circle(Point::new(c.x - 16.0, c.y - 104.0), 4.5, Color::BLACK);
    p.circle(Point::new(c.x + 16.0, c.y - 104.0), 4.5, Color::BLACK);
    let title = Rect::new(vp.x(), c.y - 24.0, vp.width(), 36.0);
    text.centered(p, "Crabby Image Viewer", title, 28.0, Color::WHITE);
    let sub = Rect::new(vp.x(), c.y + 16.0, vp.width(), 26.0);
    text.centered(
        p,
        "Drop photos or a folder here, paste an image (Ctrl+V),",
        sub,
        15.0,
        Color::WHITE.with_alpha(190),
    );
    let sub2 = Rect::new(vp.x(), c.y + 42.0, vp.width(), 26.0);
    text.centered(
        p,
        "or open one from CrabbyFiles. The whole folder becomes the gallery.",
        sub2,
        15.0,
        Color::WHITE.with_alpha(190),
    );
    let btn = demo_button(vp);
    p.rounded_rect(
        btn,
        10.0,
        if btn.contains(app.hover) {
            Color::rgb(0xff, 0x7a, 0x3d)
        } else {
            ACCENT
        },
    );
    text.centered(p, "Open demo gallery", btn, 15.0, Color::WHITE);
}

fn demo_button(vp: Rect) -> Rect {
    Rect::new(vp.center().x - 95.0, vp.center().y + 86.0, 190.0, 40.0)
}

fn draw_filmstrip(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let w = w - right_w(app);
    let mut p_owned = Painter::new(fb);
    p_owned.set_scale(scale);
    let p = &mut p_owned;
    let rects = filmstrip_rects(app, w, h);
    if rects.is_empty() {
        return;
    }
    let theme = app.theme;
    let strip = Rect::new(0.0, h - status_h() - FILM_H, w, FILM_H);
    // Navy filmstrip tray matching the toolbar/status chrome.
    let pal = suite::palette(theme.kind);
    let (top, bottom) = if theme.is_glass() {
        (Color::rgb(0x16, 0x30, 0x4f), Color::rgb(0x0b, 0x1c, 0x30))
    } else {
        (pal.chrome_top, pal.chrome_bottom)
    };
    p.rounded_rect_gradient(strip, 0.0, top, bottom);
    p.fill_rect(
        Rect::new(0.0, strip.y(), w, 1.0),
        Color::WHITE.with_alpha(40),
    );
    // Collect thumbs first (mutable cache), then paint.
    let mut thumbs: Vec<(usize, Rect, Option<Image>)> = Vec::new();
    for (i, r) in rects {
        thumbs.push((i, r, app.thumb(i).cloned()));
    }
    drop(p_owned);
    for (i, r, thumb) in thumbs {
        {
            let mut p = Painter::new(fb);
            p.set_scale(scale);
            p.rounded_rect(r, 8.0, Color::rgb(0x1a, 0x1a, 0x1e));
        }
        if let Some(img) = &thumb {
            blit_fit(fb, img, r.inset(3.0, 3.0, 3.0, 3.0), scale, false);
        }
        let mut p = Painter::new(fb);
        p.set_scale(scale);
        if thumb.is_none() {
            text.centered(&mut p, "?", r, 18.0, Color::WHITE.with_alpha(120));
        }
        if i == app.index {
            p.border(r, 8.0, 2.5, ACCENT);
        } else if r.contains(app.hover) {
            p.border(r, 8.0, 1.5, Color::WHITE.with_alpha(120));
        }
    }
}

fn draw_grid(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let mut p_owned = Painter::new(fb);
    p_owned.set_scale(scale);
    let p = &mut p_owned;
    let theme = app.theme;
    let area = Rect::new(0.0, top_h(), w - right_w(app), h - top_h() - status_h());
    p.fill_rect(
        area,
        if theme.is_glass() {
            Color::rgb(0x14, 0x26, 0x40)
        } else {
            theme.content
        },
    );
    if app.items.is_empty() {
        draw_empty(app, text, p, area);
        return;
    }
    if !app.album_title.is_empty() {
        text.draw(
            p,
            &app.album_title.clone(),
            20.0,
            area.y() + 30.0,
            20.0,
            theme.text,
        );
    }
    let mut cells: Vec<(usize, Rect, Option<Image>, String)> = Vec::new();
    for (pos, i) in app.display_indices().into_iter().enumerate() {
        let r = grid_cell(app, area.width(), pos);
        if r.bottom() < area.y() || r.y() > area.bottom() {
            continue;
        }
        cells.push((i, r, app.thumb(i).cloned(), app.items[i].name.clone()));
    }
    drop(p_owned);
    for (i, r, thumb, name) in cells {
        let img_rect = Rect::new(r.x(), r.y(), r.width(), r.height() - 26.0);
        {
            let mut p = Painter::new(fb);
            p.set_scale(scale);
            p.rounded_rect(
                r,
                10.0,
                if theme.is_glass() {
                    Color::WHITE.with_alpha(22)
                } else {
                    theme.control
                },
            );
            p.rounded_rect(img_rect, 10.0, Color::rgb(0x1a, 0x1a, 0x1e));
        }
        if let Some(img) = &thumb {
            blit_fit(fb, img, img_rect.inset(4.0, 4.0, 4.0, 4.0), scale, false);
        }
        let mut p = Painter::new(fb);
        p.set_scale(scale);
        if thumb.is_none() {
            text.centered(&mut p, "?", img_rect, 22.0, Color::WHITE.with_alpha(120));
        }
        if i == app.index {
            p.border(r, 10.0, 2.5, ACCENT);
        } else if r.contains(app.hover) {
            p.border(r, 10.0, 1.5, theme.border);
        }
        let label = text.fit(&name, 12.0, r.width() - 12.0);
        text.draw(
            &mut p,
            &label,
            r.x() + 8.0,
            r.bottom() - 8.0,
            12.0,
            theme.text,
        );
    }
}

// ---------- albums + editor surfaces ----------

fn album_card_rect(area: Rect, i: usize) -> Rect {
    let cols = if area.width() > 1000.0 {
        4usize
    } else {
        3usize
    };
    let gap = 14.0;
    let cw = (area.width() - gap * (cols as f32 + 1.0)) / cols as f32;
    let ch = 140.0;
    Rect::new(
        area.x() + gap + (i % cols) as f32 * (cw + gap),
        area.y() + 78.0 + (i / cols) as f32 * (ch + gap),
        cw,
        ch,
    )
}

fn draw_albums(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let theme = app.theme;
    let area = Rect::new(0.0, top_h(), w - right_w(app), h - top_h() - status_h());
    let (lib, index_of) = app.photo_library();
    let albums = lib.albums();
    {
        let mut p = Painter::new(fb);
        p.set_scale(scale);
        p.fill_rect(
            area,
            if theme.is_glass() {
                Color::rgb(0x14, 0x26, 0x40)
            } else {
                theme.content
            },
        );
        text.draw(&mut p, "Albums", 20.0, area.y() + 40.0, 26.0, theme.text);
        let (count, bytes, favorites) = lib.totals();
        let sub = format!(
            "{count} photos · {} · {favorites} favorites",
            human_bytes(bytes)
        );
        text.draw(&mut p, &sub, 20.0, area.y() + 64.0, 13.0, theme.text_muted);
    }
    // Collect covers first (mutable thumb cache), then paint.
    let mut cards: Vec<(Rect, String, String, AlbumKind, Option<Image>)> = Vec::new();
    for (i, album) in albums.iter().enumerate() {
        let r = album_card_rect(area, i);
        if r.y() > area.bottom() {
            continue;
        }
        let cover = album
            .cover()
            .and_then(|id| index_of.get((id - 1) as usize).copied())
            .and_then(|idx| app.thumb(idx).cloned());
        cards.push((
            r,
            album.name.clone(),
            album.count_label(),
            album.kind,
            cover,
        ));
    }
    for (r, name, count, kind, cover) in cards {
        let img_rect = Rect::new(r.x(), r.y(), r.width(), r.height() - 52.0);
        {
            let mut p = Painter::new(fb);
            p.set_scale(scale);
            p.rounded_rect(
                r,
                12.0,
                if theme.is_glass() {
                    Color::WHITE.with_alpha(24)
                } else {
                    theme.control
                },
            );
            p.rounded_rect(img_rect, 12.0, Color::rgb(0x1a, 0x1a, 0x1e));
        }
        if let Some(img) = &cover {
            blit_fit(fb, img, img_rect.inset(3.0, 3.0, 3.0, 3.0), scale, true);
        }
        let mut p = Painter::new(fb);
        p.set_scale(scale);
        if r.contains(app.hover) {
            p.border(r, 12.0, 2.0, ACCENT);
        }
        let kind_label = match kind {
            AlbumKind::AllPhotos => "LIBRARY",
            AlbumKind::Favorites => "FAVORITES",
            AlbumKind::TopRated => "TOP RATED",
            AlbumKind::Folder => "FOLDER",
            AlbumKind::Month => "MONTH",
            AlbumKind::User => "ALBUM",
        };
        let pill_w = text.width(kind_label, 10.0) + 16.0;
        let pill = Rect::new(r.x() + 10.0, r.y() + 10.0, pill_w, 20.0);
        p.rounded_rect(pill, 10.0, ACCENT);
        text.centered(&mut p, kind_label, pill, 10.0, Color::WHITE);
        let name = text.fit(&name, 15.0, r.width() - 20.0);
        text.draw(
            &mut p,
            &name,
            r.x() + 12.0,
            r.bottom() - 30.0,
            15.0,
            theme.text,
        );
        text.draw(
            &mut p,
            &count,
            r.x() + 12.0,
            r.bottom() - 11.0,
            12.0,
            theme.text_muted,
        );
    }
}

/// Editor panel layout shared by drawing and input.
struct EditLayout {
    panel: Rect,
    sliders_top: f32,
    slider_row_h: f32,
}

fn edit_layout(w: f32, h: f32) -> EditLayout {
    let top = top_h();
    EditLayout {
        panel: Rect::new(w - EDIT_W, top, EDIT_W, h - status_h() - top),
        sliders_top: top + 136.0,
        // Density-token row height, clamped so filters + export
        // options still fit the panel at large densities.
        slider_row_h: crabby_suite_ui::density_metrics().row_h.clamp(24.0, 27.0),
    }
}

/// Slider rows: 0..9 adjustments, 9 = straighten.
fn edit_slider_track(layout: &EditLayout, i: usize) -> Rect {
    Rect::new(
        layout.panel.x() + 108.0,
        layout.sliders_top + i as f32 * layout.slider_row_h + 6.0,
        layout.panel.width() - 108.0 - 52.0,
        6.0,
    )
}

/// Filter chips in the Edit panel (engine `filters::Filter`).
const FILTERS: [(Filter, &str); 9] = [
    (Filter::None, "None"),
    (Filter::GaussianBlur { sigma: 2.0 }, "Blur"),
    (
        Filter::Sharpen {
            amount: 1.2,
            sigma: 1.0,
        },
        "Sharpen",
    ),
    (Filter::EdgeDetect, "Edge"),
    (Filter::Emboss, "Emboss"),
    (Filter::Median3, "Median"),
    (Filter::Pixelate { block: 12 }, "Pixelate"),
    (Filter::Posterize { levels: 5 }, "Posterize"),
    (Filter::Invert, "Invert"),
];

#[derive(Clone, Copy, PartialEq)]
enum EditBtn {
    Undo,
    Redo,
    Auto,
    Reset,
    FlipH,
    FlipV,
    Compare,
    Export,
    Aspect(usize),
    Filter(usize),
    Format,
    MaxDim,
    ResampleKind,
}

fn edit_buttons(app: &App, layout: &EditLayout) -> Vec<(Rect, EditBtn, String)> {
    let x = layout.panel.x() + 16.0;
    let inner = layout.panel.width() - 32.0;
    let y = layout.sliders_top + 10.0 * layout.slider_row_h + 8.0;
    let mut out = Vec::new();
    let row1 = [
        (EditBtn::Undo, "Undo"),
        (EditBtn::Redo, "Redo"),
        (EditBtn::Auto, "Auto"),
        (EditBtn::Reset, "Reset"),
    ];
    for (i, (btn, label)) in row1.iter().enumerate() {
        out.push((
            Rect::new(x + i as f32 * (inner / 4.0), y, inner / 4.0 - 6.0, 32.0),
            *btn,
            label.to_string(),
        ));
    }
    // Aspect chips.
    for (i, preset) in AspectPreset::ALL.iter().enumerate() {
        out.push((
            Rect::new(
                x + i as f32 * (inner / 7.0),
                y + 42.0,
                inner / 7.0 - 5.0,
                28.0,
            ),
            EditBtn::Aspect(i),
            if *preset == AspectPreset::Original {
                "Orig".to_string()
            } else {
                preset.label().to_string()
            },
        ));
    }
    let row3 = [
        (EditBtn::FlipH, "Flip H"),
        (EditBtn::FlipV, "Flip V"),
        (EditBtn::Compare, "Before"),
    ];
    for (i, (btn, label)) in row3.iter().enumerate() {
        out.push((
            Rect::new(
                x + i as f32 * (inner / 3.0),
                y + 80.0,
                inner / 3.0 - 6.0,
                32.0,
            ),
            *btn,
            label.to_string(),
        ));
    }
    // Filter chips (3x3).
    for (i, (_, label)) in FILTERS.iter().enumerate() {
        let col = i % 3;
        let row = i / 3;
        out.push((
            Rect::new(
                x + col as f32 * (inner / 3.0),
                y + 126.0 + row as f32 * 32.0,
                inner / 3.0 - 6.0,
                28.0,
            ),
            EditBtn::Filter(i),
            label.to_string(),
        ));
    }
    // Export options: format / size cap / resampler (cycle).
    let size_label = if app.export_max_dim == 0 {
        "Full size".to_string()
    } else {
        format!("Max {}px", app.export_max_dim)
    };
    let options = [
        (
            EditBtn::Format,
            app.export_format.extension().to_uppercase(),
        ),
        (EditBtn::MaxDim, size_label),
        (EditBtn::ResampleKind, app.resample.label().to_string()),
    ];
    for (i, (btn, label)) in options.into_iter().enumerate() {
        out.push((
            Rect::new(
                x + i as f32 * (inner / 3.0),
                y + 228.0,
                inner / 3.0 - 6.0,
                30.0,
            ),
            btn,
            label,
        ));
    }
    out.push((
        Rect::new(x, y + 264.0, inner, 36.0),
        EditBtn::Export,
        format!(
            "Export edited copy ({})",
            app.export_format.extension().to_uppercase()
        ),
    ));
    out
}

fn draw_edit_panel(app: &mut App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let theme = app.theme;
    let layout = edit_layout(w, h);
    let panel = layout.panel;
    if theme.is_glass() {
        p.glass_panel(
            panel,
            0.0,
            Color::rgb(0x16, 0x2c, 0x47).with_alpha(242),
            8.0,
        );
    } else {
        p.fill_rect(panel, theme.surface);
    }
    p.line(
        Point::new(panel.x(), panel.y()),
        Point::new(panel.x(), panel.bottom()),
        1.0,
        theme.border,
    );
    let x = panel.x() + 16.0;
    text.draw(p, "Edit", x, panel.y() + 32.0, 20.0, theme.text);
    let stack = app.history.current();
    let state = if stack.is_identity() {
        "Original · no edits".to_string()
    } else {
        format!(
            "{} edit step{} · non-destructive",
            app.history.labels().len(),
            if app.history.labels().len() == 1 {
                ""
            } else {
                "s"
            }
        )
    };
    text.draw(p, &state, x, panel.y() + 54.0, 12.0, theme.text_muted);

    // Histogram of the edited preview.
    let hist_rect = Rect::new(x, panel.y() + 60.0, panel.width() - 32.0, 66.0);
    p.rounded_rect(hist_rect, 10.0, Color::rgb(0x14, 0x16, 0x1c));
    if let Some(preview) = app.edited_preview() {
        let hist = Histogram::compute(&preview);
        let bars = hist.luma_bars(72);
        let bw = (hist_rect.width() - 16.0) / bars.len() as f32;
        for (i, v) in bars.iter().enumerate() {
            let bh = (*v).powf(0.55) * (hist_rect.height() - 30.0);
            let bx = hist_rect.x() + 8.0 + i as f32 * bw;
            let by = hist_rect.bottom() - 22.0 - bh;
            let color = if i < 4 || i > bars.len() - 5 {
                ACCENT
            } else {
                Color::rgb(0xd8, 0xe2, 0xec)
            };
            p.fill_rect(Rect::new(bx, by, (bw * 0.8).max(1.0), bh.max(1.0)), color);
        }
        let (black, white) = hist.clipped();
        let clip = format!(
            "Histogram · clipped {:.1}% black · {:.1}% white",
            black * 100.0,
            white * 100.0
        );
        text.draw(
            p,
            &clip,
            hist_rect.x() + 10.0,
            hist_rect.bottom() - 7.0,
            11.0,
            Color::WHITE.with_alpha(190),
        );
    }

    // Sliders.
    let sliders = stack.adj.sliders();
    for i in 0..10 {
        let (label, value, min, max) = if i < 9 {
            sliders[i]
        } else {
            ("Straighten", stack.straighten_deg, -15.0, 15.0)
        };
        let row_y = layout.sliders_top + i as f32 * layout.slider_row_h;
        if i == app.edit_focus {
            p.rounded_rect(
                Rect::new(
                    x - 6.0,
                    row_y - 3.0,
                    panel.width() - 20.0,
                    layout.slider_row_h,
                ),
                7.0,
                ACCENT.with_alpha(28),
            );
        }
        text.draw(p, label, x, row_y + 14.0, 12.5, theme.text);
        let track = edit_slider_track(&layout, i);
        let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
        p.rounded_rect(track, 3.0, theme.border.with_alpha(140));
        // Center tick for bipolar sliders.
        if min < 0.0 {
            let cx = track.x() + track.width() / 2.0;
            p.line(
                Point::new(cx, track.y() - 3.0),
                Point::new(cx, track.bottom() + 3.0),
                1.0,
                theme.text_faint,
            );
        }
        if min < 0.0 {
            let cx = track.x() + track.width() / 2.0;
            let kx = track.x() + track.width() * frac;
            let (fx, fw) = if kx >= cx {
                (cx, kx - cx)
            } else {
                (kx, cx - kx)
            };
            if fw > 1.0 {
                p.rounded_rect(Rect::new(fx, track.y(), fw, track.height()), 3.0, ACCENT);
            }
        } else {
            let fill_w = (track.width() * frac).max(6.0);
            p.rounded_rect(
                Rect::new(track.x(), track.y(), fill_w, track.height()),
                3.0,
                ACCENT,
            );
        }
        p.circle(
            Point::new(track.x() + track.width() * frac, track.center().y),
            8.0,
            Color::WHITE,
        );
        p.circle(
            Point::new(track.x() + track.width() * frac, track.center().y),
            8.0,
            ACCENT.with_alpha(0),
        );
        let shown = if i == 0 {
            format!("{value:+.2}")
        } else if i == 9 {
            format!("{value:+.1}°")
        } else {
            format!("{:+.0}", value * 100.0)
        };
        text.draw(
            p,
            &shown,
            track.right() + 8.0,
            row_y + 14.0,
            12.0,
            theme.text_muted,
        );
    }

    // Filter heading above the chips.
    text.draw(
        p,
        &format!("Filter · {}", app.filter.label()),
        x,
        layout.sliders_top + 10.0 * layout.slider_row_h + 8.0 + 122.0,
        12.0,
        theme.text_muted,
    );
    // Buttons.
    for (r, btn, label) in edit_buttons(app, &layout) {
        let enabled = match btn {
            EditBtn::Undo => app.history.can_undo(),
            EditBtn::Redo => app.history.can_redo(),
            _ => true,
        };
        let accent = btn == EditBtn::Export
            || (btn == EditBtn::Compare && app.compare_before)
            || matches!(btn, EditBtn::Filter(i) if FILTERS[i].0 == app.filter);
        let style = if accent {
            suite::Btn::Accent
        } else {
            suite::Btn::Normal
        };
        suite::button_surface(
            p,
            r,
            style,
            &suite::palette(theme.kind),
            suite::BtnState {
                hover: r.contains(app.hover) && enabled,
                ..Default::default()
            },
        );
        let color = if accent {
            Color::WHITE
        } else if enabled {
            theme.text
        } else {
            theme.text_faint
        };
        text.centered(p, &label, r, 12.5, color);
    }
    let _crop_label = if stack.crop.is_full() {
        "Crop: full frame".to_string()
    } else {
        let (ow, oh) = app
            .image
            .as_ref()
            .map(|img| stack.output_dims(img.width, img.height))
            .unwrap_or((0, 0));
        format!("Crop output: {ow} × {oh} px")
    };
}

fn draw_info(app: &App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let theme = app.theme;
    let top = if app.chrome { top_h() } else { 0.0 };
    let bottom = if app.chrome { h - status_h() } else { h };
    let panel = Rect::new(w - INFO_W, top, INFO_W, bottom - top);
    if theme.is_glass() {
        p.glass_panel(
            panel,
            0.0,
            Color::rgb(0x16, 0x2c, 0x47).with_alpha(238),
            8.0,
        );
    } else {
        p.fill_rect(panel, theme.surface);
    }
    p.line(
        Point::new(panel.x(), top),
        Point::new(panel.x(), bottom),
        1.0,
        theme.border,
    );
    text.draw(p, "Info", panel.x() + 18.0, top + 34.0, 19.0, theme.text);
    let name = app.current().map(|i| i.name.clone()).unwrap_or_default();
    let name = text.fit(&name, 13.0, INFO_W - 36.0);
    text.draw(
        p,
        &name,
        panel.x() + 18.0,
        top + 58.0,
        13.0,
        theme.text_muted,
    );
    let mut rows: Vec<(String, String)> = Vec::new();
    if let Some(img) = &app.image {
        rows.push((
            "Dimensions".into(),
            format!("{} × {} px", img.width, img.height),
        ));
        let mp = img.width as f64 * img.height as f64 / 1_000_000.0;
        rows.push(("Megapixels".into(), format!("{mp:.1} MP")));
    }
    if let Some(anim) = &app.anim {
        rows.push(("Animation".into(), format!("{} frames", anim.frames.len())));
    }
    rows.extend(app.fields.iter().cloned());
    if rows.is_empty() {
        text.draw(
            p,
            "No EXIF metadata in this image.",
            panel.x() + 18.0,
            top + 96.0,
            13.0,
            theme.text_muted,
        );
        return;
    }
    let mut y = top + 88.0;
    for (label, value) in rows {
        if y > bottom - 16.0 {
            break;
        }
        text.draw(p, &label, panel.x() + 18.0, y, 12.5, theme.text_faint);
        let value = text.fit(&value, 13.5, INFO_W - 140.0);
        let vw = text.width(&value, 13.5);
        text.draw(p, &value, panel.right() - 18.0 - vw, y, 13.5, theme.text);
        y += 27.0;
        p.line(
            Point::new(panel.x() + 18.0, y - 18.0),
            Point::new(panel.right() - 18.0, y - 18.0),
            1.0,
            theme.border.with_alpha(90),
        );
    }
}

fn draw_status(app: &App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let theme = app.theme;
    // Navy status band matching the toolbar (suite chrome pair).
    let pal = suite::palette(theme.kind);
    let bar = Rect::new(0.0, h - status_h(), w, status_h());
    let (top, bottom) = if theme.is_glass() {
        (Color::rgb(0x1b, 0x3a, 0x5f), Color::rgb(0x0b, 0x1c, 0x30))
    } else {
        (pal.chrome_top, pal.chrome_bottom)
    };
    p.rounded_rect_gradient(bar, 0.0, top, bottom);
    p.fill_rect(Rect::new(0.0, bar.y(), w, 1.0), suite::CRAB.with_alpha(160));
    let left = if app.items.is_empty() {
        "No image open".to_string()
    } else {
        let dims = app
            .image
            .as_ref()
            .map(|i| format!(" · {}×{}", i.width, i.height))
            .unwrap_or_default();
        format!(
            "{} / {}{} · {}",
            app.index + 1,
            app.items.len(),
            dims,
            app.current().map(|i| i.name.as_str()).unwrap_or("")
        )
    };
    let left = text.fit(&left, 12.5, w * 0.42);
    text.draw(p, &left, 14.0, bar.center().y + 4.5, 12.5, pal.on_chrome);
    let hint = if !app.status.is_empty() {
        app.status.clone()
    } else if app.edit_open {
        "Drag sliders · Ctrl+Z undo · Ctrl+Y redo · E close editor".into()
    } else if app.albums_open {
        "Click an album to open it · A back to viewer".into()
    } else if app.grid {
        "Click to select · double-click or Enter to open · G back to viewer".into()
    } else {
        "Scroll zoom · drag pan · double-click fit/100% · arrow keys navigate · I info · G gallery"
            .into()
    };
    let hint = text.fit(&hint, 12.5, w * 0.44);
    text.draw(
        p,
        &hint,
        w / 2.0 - text.width(&hint, 12.5) / 2.0,
        bar.center().y + 4.5,
        12.5,
        pal.on_chrome_muted,
    );
    let right = if app.image.is_none() {
        String::new()
    } else {
        format!(
            "{}%{}",
            (app.transform.scale * 100.0).round() as i64,
            match app.transform.rotation {
                Rotation::Deg0 => "",
                Rotation::Deg90 => " · rot 90",
                Rotation::Deg180 => " · rot 180",
                Rotation::Deg270 => " · rot 270",
            }
        )
    };
    text.draw(
        p,
        &right,
        w - text.width(&right, 12.5) - 14.0,
        bar.center().y + 4.5,
        12.5,
        pal.on_chrome,
    );
}

// ---------- input ----------
fn click(app: &mut App, x: f32, y: f32, w: f32, h: f32) {
    let pt = Point::new(x, y);
    let vp = viewport(app, w, h);
    if app.chrome && y < top_h() {
        for (r, action, _) in toolbar(app, w) {
            if r.contains(pt) {
                app.do_action(action, vp);
                return;
            }
        }
        return;
    }
    if app.items.is_empty() {
        if demo_button(vp).contains(pt) {
            app.open_demo();
        }
        return;
    }
    if app.albums_open {
        let area = Rect::new(0.0, top_h(), w - right_w(app), h - top_h() - status_h());
        let (lib, index_of) = app.photo_library();
        for (i, album) in lib.albums().iter().enumerate() {
            if album_card_rect(area, i).contains(pt) {
                let indices: Vec<usize> = album
                    .photo_ids
                    .iter()
                    .filter_map(|id| index_of.get((id - 1) as usize).copied())
                    .collect();
                if let Some(first) = indices.first() {
                    app.goto(*first);
                }
                app.album_title = album.name.clone();
                app.album_filter = Some(indices);
                app.albums_open = false;
                app.grid = true;
                app.grid_scroll = 0.0;
                return;
            }
        }
        return;
    }
    if app.edit_open && x >= w - EDIT_W {
        edit_panel_click(app, pt, w, h);
        return;
    }
    if app.grid {
        let area_w = w - right_w(app);
        for (pos, i) in app.display_indices().into_iter().enumerate() {
            if grid_cell(app, area_w, pos).contains(pt) {
                let double = app
                    .last_click
                    .map(|(t, p)| t.elapsed() < Duration::from_millis(450) && p.distance(pt) < 10.0)
                    .unwrap_or(false);
                if double && i == app.index {
                    app.grid = false;
                } else {
                    app.goto(i);
                }
                app.last_click = Some((Instant::now(), pt));
                return;
            }
        }
        return;
    }
    for (i, r) in filmstrip_rects(app, w - right_w(app), h) {
        if r.contains(pt) {
            app.goto(i);
            return;
        }
    }
    if vp.contains(pt) {
        let double = app
            .last_click
            .map(|(t, p)| t.elapsed() < Duration::from_millis(450) && p.distance(pt) < 10.0)
            .unwrap_or(false);
        if double {
            if app.fit_mode {
                if let Some(img) = &app.image {
                    let (iw, ih) = (img.width, img.height);
                    app.transform.set_scale_at(vp, iw, ih, pt, 1.0);
                    app.fit_mode = false;
                }
            } else {
                app.fit_mode = true;
                app.fit_pending = true;
            }
            app.last_click = None;
        } else {
            app.last_click = Some((Instant::now(), pt));
        }
    }
}

fn edit_slider_value(app: &mut App, index: usize, frac: f32) {
    let mut stack = app.history.current();
    if index < 9 {
        let (_, _, min, max) = stack.adj.sliders()[index];
        stack
            .adj
            .set_slider(index, min + frac.clamp(0.0, 1.0) * (max - min));
    } else {
        stack.straighten_deg = -15.0 + frac.clamp(0.0, 1.0) * 30.0;
    }
    app.history.replace_current(stack);
    app.preview_cache = None;
}

fn edit_slider_label(index: usize) -> &'static str {
    match index {
        0 => "Exposure",
        1 => "Brightness",
        2 => "Contrast",
        3 => "Highlights",
        4 => "Shadows",
        5 => "Saturation",
        6 => "Temperature",
        7 => "Tint",
        8 => "Vignette",
        _ => "Straighten",
    }
}

/// Keyboard slider adjustment (Tab focuses, arrows nudge).
fn edit_slider_nudge(app: &mut App, dir: f32) {
    let i = app.edit_focus.min(9);
    let stack = app.history.current();
    let sliders = stack.adj.sliders();
    let (value, min, max) = if i < 9 {
        let (_, v, lo, hi) = sliders[i];
        (v, lo, hi)
    } else {
        (stack.straighten_deg, -15.0, 15.0)
    };
    let frac = ((value - min) / (max - min) + dir * 0.04).clamp(0.0, 1.0);
    let start = app.history.current();
    edit_slider_value(app, i, frac);
    app.history.commit_from(edit_slider_label(i), start);
    app.status = format!("{} (Tab focus, arrows adjust)", edit_slider_label(i));
}

fn edit_panel_click(app: &mut App, pt: Point, w: f32, h: f32) {
    let layout = edit_layout(w, h);
    for i in 0..10 {
        let track = edit_slider_track(&layout, i);
        let hit = Rect::new(
            track.x() - 6.0,
            track.y() - 10.0,
            track.width() + 12.0,
            26.0,
        );
        if hit.contains(pt) {
            let start = app.history.current();
            let frac = (pt.x - track.x()) / track.width();
            edit_slider_value(app, i, frac);
            app.history.commit_from(edit_slider_label(i), start);
            return;
        }
    }
    for (r, btn, _) in edit_buttons(app, &layout) {
        if !r.contains(pt) {
            continue;
        }
        let stack = app.history.current();
        match btn {
            EditBtn::Undo => {
                if let Some(label) = app.history.undo() {
                    app.status = format!("Undid {label}");
                    app.preview_cache = None;
                }
            }
            EditBtn::Redo => {
                if let Some(label) = app.history.redo() {
                    app.status = format!("Redid {label}");
                    app.preview_cache = None;
                }
            }
            EditBtn::Auto => {
                if let Some(img) = app.image.clone() {
                    let mut next = stack;
                    next.adj = auto_enhance(&img);
                    if app.history.apply("Auto enhance", next) {
                        app.status = "Auto enhance applied".into();
                        app.preview_cache = None;
                    }
                }
            }
            EditBtn::Reset => {
                let had_filter = !app.filter.is_none();
                app.filter = Filter::None;
                if app.history.reset() || had_filter {
                    app.status = "Edits and filter reset".into();
                    app.preview_cache = None;
                }
            }
            EditBtn::FlipH => {
                let mut next = stack;
                next.flip_h = !next.flip_h;
                app.history.apply("Flip horizontal", next);
                app.preview_cache = None;
            }
            EditBtn::FlipV => {
                let mut next = stack;
                next.flip_v = !next.flip_v;
                app.history.apply("Flip vertical", next);
                app.preview_cache = None;
            }
            EditBtn::Compare => app.compare_before = !app.compare_before,
            EditBtn::Export => app.export_edited(),
            EditBtn::Filter(i) => {
                app.filter = FILTERS[i].0;
                app.preview_cache = None;
                app.status = format!(
                    "Filter: {} (preview + export; original untouched)",
                    app.filter.label()
                );
            }
            EditBtn::Format => {
                app.export_format = match app.export_format {
                    ExportFormat::Ppm => ExportFormat::Bmp,
                    ExportFormat::Bmp => ExportFormat::Ppm,
                };
                app.status = format!(
                    "Export format {} (PPM/BMP only: no JPEG/PNG encoder yet)",
                    app.export_format.extension().to_uppercase()
                );
            }
            EditBtn::MaxDim => {
                app.export_max_dim = match app.export_max_dim {
                    0 => 2048,
                    2048 => 1024,
                    1024 => 640,
                    _ => 0,
                };
                app.status = if app.export_max_dim == 0 {
                    "Export at full size".into()
                } else {
                    format!("Export capped at {}px long edge", app.export_max_dim)
                };
            }
            EditBtn::ResampleKind => {
                app.resample = match app.resample {
                    Resample::Bicubic => Resample::AreaAverage,
                    Resample::AreaAverage => Resample::Bilinear,
                    Resample::Bilinear => Resample::Nearest,
                    Resample::Nearest => Resample::Bicubic,
                };
                app.status = format!("Resampler: {}", app.resample.label());
            }
            EditBtn::Aspect(i) => {
                if let Some(img) = &app.image {
                    let preset = AspectPreset::ALL[i];
                    let mut next = stack;
                    next.crop = match preset.ratio(img.width, img.height) {
                        Some(ratio) => {
                            CropRect::centered_aspect(img.width, img.height, Some(ratio))
                        }
                        None => CropRect::FULL,
                    };
                    if app.history.apply(format!("Crop {}", preset.label()), next) {
                        app.preview_cache = None;
                    }
                }
            }
        }
        return;
    }
}

fn key(app: &mut App, key: Key, ctrl: bool, vp: Rect) -> bool {
    // Returns true to quit.
    match key {
        Key::Escape => {
            if app.edit_open {
                app.edit_open = false;
            } else if app.albums_open {
                app.albums_open = false;
            } else if app.grid {
                app.grid = false;
            } else if !app.chrome {
                app.chrome = true;
            } else if app.info {
                app.info = false;
            }
        }
        Key::Tab if app.edit_open => app.edit_focus = (app.edit_focus + 1) % 10,
        Key::Left if app.edit_open => edit_slider_nudge(app, -1.0),
        Key::Right if app.edit_open => edit_slider_nudge(app, 1.0),
        Key::Left => app.step(-1),
        Key::Right => app.step(1),
        Key::Home => app.goto(0),
        Key::End => {
            if !app.items.is_empty() {
                app.goto(app.items.len() - 1)
            }
        }
        Key::PageDown => app.step(10.min(app.items.len().max(1) as i32)),
        Key::PageUp => app.step(-10),
        Key::Space => app.do_action(Action::Slideshow, vp),
        Key::Enter if app.grid => app.grid = false,
        Key::Up if app.grid => {
            let cols = grid_cols(vp.width()) as i32;
            app.step(-cols);
        }
        Key::Down if app.grid => {
            let cols = grid_cols(vp.width()) as i32;
            app.step(cols);
        }
        Key::Char(c) if !ctrl => match c.to_ascii_lowercase() {
            'g' => app.do_action(Action::Gallery, vp),
            'a' => app.do_action(Action::Albums, vp),
            'e' => app.do_action(Action::Edit, vp),
            'i' => app.do_action(Action::Info, vp),
            'r' => app.do_action(Action::Rotate, vp),
            't' => app.do_action(Action::Theme, vp),
            'f' if app.edit_open => {
                let cur = FILTERS
                    .iter()
                    .position(|(f, _)| *f == app.filter)
                    .unwrap_or(0);
                app.filter = FILTERS[(cur + 1) % FILTERS.len()].0;
                app.preview_cache = None;
                app.status = format!("Filter: {}", app.filter.label());
            }
            'f' => app.chrome = !app.chrome,
            '+' | '=' => app.zoom_by(vp, vp.center(), 1.25),
            '-' | '_' => app.zoom_by(vp, vp.center(), 1.0 / 1.25),
            '0' => app.do_action(Action::Fit, vp),
            '1' => app.do_action(Action::Actual, vp),
            _ => {}
        },
        _ => {}
    }
    false
}

// ---------- main ----------
struct Args {
    demo: bool,
    theme: ThemeKind,
    render: Option<PathBuf>,
    view: String,
    size: (u32, u32),
    info: Option<PathBuf>,
    list: Option<PathBuf>,
    paths: Vec<PathBuf>,
}

fn parse_args() -> Args {
    let mut args = Args {
        demo: std::env::var("CRABBY_IMAGE_DEMO").is_ok(),
        theme: match std::env::var("CRABBY_IMAGE_THEME").as_deref() {
            Ok("light") => ThemeKind::Light,
            Ok("dark") => ThemeKind::Dark,
            _ => ThemeKind::Glass,
        },
        render: std::env::var("CRABBY_IMAGE_RENDER").ok().map(PathBuf::from),
        view: std::env::var("CRABBY_IMAGE_VIEW").unwrap_or_else(|_| "viewer".into()),
        size: (1280, 800),
        info: None,
        list: None,
        paths: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--demo" => args.demo = true,
            "--theme" => {
                args.theme = match it.next().as_deref() {
                    Some("light") => ThemeKind::Light,
                    Some("dark") => ThemeKind::Dark,
                    _ => ThemeKind::Glass,
                }
            }
            "--render" => args.render = it.next().map(PathBuf::from),
            "--view" => args.view = it.next().unwrap_or_else(|| "viewer".into()),
            "--size" => {
                if let Some(s) = it.next() {
                    if let Some((a, b)) = s.split_once('x') {
                        args.size = (a.parse().unwrap_or(1280), b.parse().unwrap_or(800));
                    }
                }
            }
            "--info" => args.info = it.next().map(PathBuf::from),
            "--list" => args.list = it.next().map(PathBuf::from),
            "--help" | "-h" => {
                println!(
                    "Crabby Image Viewer\n\nUsage: crabby-image-viewer [photo-or-folder ...]\n       crabby-image-viewer --demo\n       crabby-image-viewer --info photo.jpg\n       crabby-image-viewer --list folder\n\nKeys: scroll zoom, drag pan, double-click fit/100%, arrows navigate,\nG gallery, I EXIF info, R rotate, F immersive, T theme, Space slideshow,\n0 fit, 1 actual size, Ctrl+V paste image, Ctrl+C copy path."
                );
                std::process::exit(0);
            }
            _ => args.paths.push(PathBuf::from(arg)),
        }
    }
    args
}

fn main() {
    platform::enable_dpi_awareness();
    let args = parse_args();

    if let Some(path) = &args.info {
        match std::fs::read(path) {
            Ok(data) => {
                println!(
                    "{} ({}, {})",
                    path.display(),
                    format_name(&data),
                    human_bytes(data.len() as u64)
                );
                if let Ok(img) = decode_image(&data) {
                    println!("Dimensions: {} x {} px", img.width, img.height);
                }
                let fields = parse_exif_fields(&data);
                if fields.is_empty() {
                    println!("No EXIF metadata.");
                }
                for (label, value) in fields {
                    println!("{label}: {value}");
                }
            }
            Err(e) => {
                eprintln!("crabby-image-viewer: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(path) = &args.list {
        let (paths, _) = scan_gallery(path);
        for p in paths {
            println!("{}", p.display());
        }
        return;
    }

    let mut app = App::new(suite::theme_for(args.theme));
    if args.demo {
        app.open_demo();
    } else if let Some(first) = args.paths.first() {
        let (paths, index) = scan_gallery(first);
        if paths.is_empty() {
            app.error = Some(format!("No images found at {}", first.display()));
            app.items = vec![Item {
                name: first.display().to_string(),
                path: Some(first.clone()),
                demo: None,
            }];
        } else {
            app.open_paths(paths, index);
        }
        // Extra explicit paths join the gallery too.
        for extra in args.paths.iter().skip(1) {
            if extra.is_file() && !app.items.iter().any(|i| i.path.as_ref() == Some(extra)) {
                app.items.push(Item {
                    name: extra
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    path: Some(extra.clone()),
                    demo: None,
                });
            }
        }
    }
    match args.view.as_str() {
        "gallery" | "grid" => app.grid = true,
        "albums" => app.albums_open = true,
        "edit" => {
            app.edit_open = true;
            // A representative edit so screenshots show the real
            // pipeline (crop + adjustments + vignette + straighten).
            let mut stack = EditStack::default();
            if let Some(img) = &app.image {
                stack.crop = CropRect::centered_aspect(img.width, img.height, Some(1.5));
            }
            stack.adj.exposure_ev = 0.35;
            stack.adj.contrast = 0.18;
            stack.adj.saturation = 0.22;
            stack.adj.temperature = 0.15;
            stack.adj.vignette = 0.35;
            stack.straighten_deg = -1.5;
            app.history.apply("Crop 3:2", stack);
            app.filter = Filter::Sharpen {
                amount: 1.2,
                sigma: 1.0,
            };
            app.export_format = ExportFormat::Bmp;
            app.export_max_dim = 2048;
            app.status = "Non-destructive edit + Sharpen filter · original untouched".into();
        }
        "exif" | "info" => app.info = true,
        "zoom" => {
            app.fit_mode = false;
            app.fit_pending = false;
            // Applied after first layout below via a marker status.
            app.status = "__zoom__".into();
        }
        _ => {}
    }

    let text = Text::load();
    if let Some(path) = &args.render {
        let (w, h) = args.size;
        let mut fb = Framebuffer::new(w, h);
        draw(&mut app, &text, &mut fb, w as f32, h as f32, 1.0);
        if app.status == "__zoom__" {
            app.status.clear();
            let vp = viewport(&app, w as f32, h as f32);
            app.apply_fit(vp);
            app.zoom_by(
                vp,
                Point::new(vp.center().x + 120.0, vp.center().y - 60.0),
                3.0,
            );
            app.info = true;
            draw(&mut app, &text, &mut fb, w as f32, h as f32, 1.0);
        }
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        for px in fb.pixels() {
            ppm.extend_from_slice(&[
                ((px >> 16) & 0xff) as u8,
                ((px >> 8) & 0xff) as u8,
                (px & 0xff) as u8,
            ]);
        }
        std::fs::write(path, ppm).expect("write render");
        println!("rendered {}", path.display());
        return;
    }

    let title = app
        .current()
        .map(|i| format!("{} — Crabby Image Viewer", i.name))
        .unwrap_or_else(|| "Crabby Image Viewer".into());
    let config = WindowConfig {
        title,
        width: 1180,
        height: 780,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-image-viewer: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    let mut last_title = String::new();
    loop {
        let timeout = if app.anim.is_some() || app.slideshow {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(500)
        };
        let mut dirty = app.tick();
        match window.next_event(timeout) {
            Some(Event::Close) => break,
            Some(Event::Resize { width, height }) => {
                w = width;
                h = height;
                dirty = true;
            }
            Some(Event::MouseMove { x, y, .. }) => {
                app.hover = Point::new(x as f32, y as f32);
                if let Some((index, _)) = app.edit_drag {
                    let layout = edit_layout(w as f32, h as f32);
                    let track = edit_slider_track(&layout, index);
                    let frac = (x as f32 - track.x()) / track.width();
                    edit_slider_value(&mut app, index, frac);
                }
                if let Some((start, start_pan)) = app.drag {
                    let dx = x as f32 - start.x;
                    let dy = y as f32 - start.y;
                    if dx.abs() + dy.abs() > 3.0 {
                        app.dragged = true;
                        app.fit_mode = false;
                        app.transform.pan = Point::new(start_pan.x + dx, start_pan.y + dy);
                        if let Some(img) = &app.image {
                            let (iw, ih) = (img.width, img.height);
                            let vp = viewport(&app, w as f32, h as f32);
                            app.transform.clamp_pan(vp, iw, ih);
                        }
                    }
                }
                dirty = true;
            }
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => {
                if app.edit_open && (x as f32) >= w as f32 - EDIT_W {
                    let layout = edit_layout(w as f32, h as f32);
                    for i in 0..10 {
                        let track = edit_slider_track(&layout, i);
                        let hit = Rect::new(
                            track.x() - 6.0,
                            track.y() - 10.0,
                            track.width() + 12.0,
                            26.0,
                        );
                        if hit.contains(Point::new(x as f32, y as f32)) {
                            app.edit_drag = Some((i, app.history.current()));
                            let frac = (x as f32 - track.x()) / track.width();
                            edit_slider_value(&mut app, i, frac);
                            break;
                        }
                    }
                }
                app.drag = Some((Point::new(x as f32, y as f32), app.transform.pan));
                app.dragged = false;
                dirty = true;
            }
            Some(Event::MouseUp {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => {
                if let Some((index, start)) = app.edit_drag.take() {
                    app.history.commit_from(edit_slider_label(index), start);
                    app.drag = None;
                    app.dragged = false;
                    // Skip the click path: the drag already applied.
                    {
                        let title = app
                            .current()
                            .map(|i| format!("{} — Crabby Image Viewer", i.name))
                            .unwrap_or_else(|| "Crabby Image Viewer".into());
                        if title != last_title {
                            window.set_title(&title);
                            last_title = title;
                        }
                        let scale = window.scale_factor();
                        let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
                        let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
                        draw(&mut app, &text, &mut fb, w as f32, h as f32, scale);
                        window.present(fb.pixels(), pw, ph);
                    }
                    continue;
                }
                let was_drag = app.dragged;
                app.drag = None;
                app.dragged = false;
                if !was_drag {
                    click(&mut app, x as f32, y as f32, w as f32, h as f32);
                }
                dirty = true;
            }
            Some(Event::Wheel {
                x,
                y,
                delta_y,
                modifiers,
                ..
            }) => {
                if app.grid {
                    app.grid_scroll = (app.grid_scroll + delta_y * 48.0).max(0.0);
                } else if modifiers.shift {
                    if delta_y > 0.0 {
                        app.step(1);
                    } else if delta_y < 0.0 {
                        app.step(-1);
                    }
                } else {
                    let vp = viewport(&app, w as f32, h as f32);
                    let factor = 1.15f32.powf(-delta_y);
                    app.zoom_by(vp, Point::new(x as f32, y as f32), factor);
                }
                dirty = true;
            }
            Some(Event::Key {
                key: k,
                pressed: true,
                modifiers,
            }) => {
                if modifiers.primary() {
                    match k {
                        Key::Char('v') | Key::Char('V') => window.request_clipboard_image(),
                        Key::Char('z') | Key::Char('Z') => {
                            if let Some(label) = app.history.undo() {
                                app.status = format!("Undid {label}");
                                app.preview_cache = None;
                            }
                        }
                        Key::Char('y') | Key::Char('Y') => {
                            if let Some(label) = app.history.redo() {
                                app.status = format!("Redid {label}");
                                app.preview_cache = None;
                            }
                        }
                        Key::Char('c') | Key::Char('C') => {
                            if let Some(path) = app.current().and_then(|i| i.path.clone()) {
                                window.set_clipboard_text(path.display().to_string());
                                app.status = "Path copied".into();
                            }
                        }
                        _ => {}
                    }
                } else {
                    let vp = viewport(&app, w as f32, h as f32);
                    key(&mut app, k, false, vp);
                }
                dirty = true;
            }
            Some(Event::PasteImage { bytes, .. }) => {
                if !bytes.is_empty() {
                    app.fields = parse_exif_fields(&bytes);
                    match decode_image(&bytes) {
                        Ok(img) => {
                            let img = match parse_orientation(&bytes) {
                                Some(o) if o != 1 => apply_orientation(img, o),
                                _ => img,
                            };
                            app.items = vec![Item {
                                name: "Pasted image".into(),
                                path: None,
                                demo: None,
                            }];
                            app.index = 0;
                            app.image = Some(img);
                            app.anim = None;
                            app.error = None;
                            app.fit_mode = true;
                            app.fit_pending = true;
                            app.grid = false;
                            app.status = "Pasted image".into();
                        }
                        Err(e) => {
                            app.status = format!("Clipboard image could not be decoded ({e})")
                        }
                    }
                }
                dirty = true;
            }
            Some(Event::DropFiles { paths, .. }) => {
                if let Some(first) = paths.first() {
                    let (gallery, index) = scan_gallery(first);
                    if !gallery.is_empty() {
                        app.open_paths(gallery, index);
                        app.status = format!("{} images", app.items.len());
                    }
                }
                dirty = true;
            }
            _ => {}
        }
        if dirty {
            let title = app
                .current()
                .map(|i| format!("{} — Crabby Image Viewer", i.name))
                .unwrap_or_else(|| "Crabby Image Viewer".into());
            if title != last_title {
                window.set_title(&title);
                last_title = title;
            }
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&mut app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
        }
    }
}

#[cfg(test)]
mod gui_wiring_tests {
    use super::*;

    #[test]
    fn filter_and_export_options_drive_pipeline() {
        let mut app = App::new(suite::theme_for(ThemeKind::Light));
        app.open_demo();
        app.edit_open = true;
        // Filter chip click path (same code as mouse).
        let layout = edit_layout(1280.0, 800.0);
        let (rect, _, _) = edit_buttons(&app, &layout)
            .into_iter()
            .find(|(_, b, _)| *b == EditBtn::Filter(8))
            .unwrap();
        edit_panel_click(&mut app, rect.center(), 1280.0, 800.0);
        assert_eq!(app.filter, Filter::Invert);
        assert!(app.edited_preview().is_some());
        // Format / size / resample cycle honestly.
        for btn in [EditBtn::Format, EditBtn::MaxDim, EditBtn::ResampleKind] {
            let layout = edit_layout(1280.0, 800.0);
            let (rect, _, _) = edit_buttons(&app, &layout)
                .into_iter()
                .find(|(_, b, _)| *b == btn)
                .unwrap();
            edit_panel_click(&mut app, rect.center(), 1280.0, 800.0);
        }
        assert_eq!(app.export_format, ExportFormat::Bmp);
        assert_eq!(app.export_max_dim, 2048);
        // Keyboard: Tab focus + arrow nudge changes a slider.
        let before = app.history.current().adj.exposure_ev;
        key(
            &mut app,
            Key::Right,
            false,
            Rect::new(0.0, 0.0, 900.0, 700.0),
        );
        assert!(app.history.current().adj.exposure_ev > before);
    }
}
