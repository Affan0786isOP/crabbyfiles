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
                self.grid_scroll = 0.0;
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
            Action::Info => self.info = !self.info,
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
        let info = if app.info { INFO_W } else { 0.0 };
        return Rect::new(0.0, 0.0, (w - info).max(50.0), h);
    }
    let film = if app.items.len() > 1 { FILM_H } else { 0.0 };
    let info = if app.info { INFO_W } else { 0.0 };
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
    let defs: [(Action, String, f32); 12] = [
        (Action::Gallery, "Gallery".into(), 72.0),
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
    if app.items.len() < 2 || app.grid || !app.chrome {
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
    Rect::new(
        16.0 + (i % cols) as f32 * GRID_CELL_W,
        top_h() + 14.0 + (i / cols) as f32 * GRID_CELL_H - app.grid_scroll,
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
    if app.grid {
        draw_grid(app, text, fb, w, h, scale);
    } else {
        draw_canvas(app, text, fb, vp, scale);
    }
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    if app.info {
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
    let bar = Rect::new(0.0, 0.0, w, top_h());
    if theme.is_glass() {
        p.glass_panel(bar, 0.0, Color::rgb(0x12, 0x22, 0x38).with_alpha(215), 6.0);
    } else {
        p.fill_rect(bar, theme.surface);
    }
    p.line(
        Point::new(0.0, top_h()),
        Point::new(w, top_h()),
        1.0,
        theme.border,
    );
    // Crab mark.
    p.circle(Point::new(28.0, top_h() / 2.0), 13.0, ACCENT);
    p.circle(Point::new(23.0, top_h() / 2.0 - 4.0), 3.0, Color::WHITE);
    p.circle(Point::new(33.0, top_h() / 2.0 - 4.0), 3.0, Color::WHITE);
    p.circle(Point::new(23.0, top_h() / 2.0 - 4.0), 1.4, Color::BLACK);
    p.circle(Point::new(33.0, top_h() / 2.0 - 4.0), 1.4, Color::BLACK);
    let buttons = toolbar(app, w);
    let title_max = buttons.first().map(|b| b.0.x()).unwrap_or(w) - 56.0;
    let title = app
        .current()
        .map(|i| i.name.clone())
        .unwrap_or_else(|| "Crabby Image Viewer".into());
    let title = text.fit(&title, 16.0, title_max.max(40.0));
    text.draw(p, &title, 50.0, top_h() / 2.0 + 6.0, 16.0, theme.text);
    for (r, action, label) in buttons {
        let active = matches!(
            (action, app.grid, app.info, app.slideshow, app.fit_mode),
            (Action::Gallery, true, _, _, _)
                | (Action::Info, _, true, _, _)
                | (Action::Slideshow, _, _, true, _)
                | (Action::Fit, _, _, _, true)
        );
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
    let w = w - if app.info { INFO_W } else { 0.0 };
    let mut p_owned = Painter::new(fb);
    p_owned.set_scale(scale);
    let p = &mut p_owned;
    let rects = filmstrip_rects(app, w, h);
    if rects.is_empty() {
        return;
    }
    let theme = app.theme;
    let strip = Rect::new(0.0, h - status_h() - FILM_H, w, FILM_H);
    if theme.is_glass() {
        p.glass_panel(
            strip,
            0.0,
            Color::rgb(0x12, 0x22, 0x38).with_alpha(200),
            6.0,
        );
    } else {
        p.fill_rect(strip, theme.surface);
    }
    p.line(
        Point::new(0.0, strip.y()),
        Point::new(w, strip.y()),
        1.0,
        theme.border,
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
    let area = Rect::new(
        0.0,
        top_h(),
        w - if app.info { INFO_W } else { 0.0 },
        h - top_h() - status_h(),
    );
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
    let mut cells: Vec<(usize, Rect, Option<Image>, String)> = Vec::new();
    for i in 0..app.items.len() {
        let r = grid_cell(app, area.width(), i);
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
    let bar = Rect::new(0.0, h - status_h(), w, status_h());
    if theme.is_glass() {
        p.glass_panel(bar, 0.0, Color::rgb(0x12, 0x22, 0x38).with_alpha(215), 6.0);
    } else {
        p.fill_rect(bar, theme.surface);
    }
    p.line(
        Point::new(0.0, bar.y()),
        Point::new(w, bar.y()),
        1.0,
        theme.border,
    );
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
    text.draw(p, &left, 14.0, bar.center().y + 4.5, 12.5, theme.text_muted);
    let hint = if !app.status.is_empty() {
        app.status.clone()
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
        theme.text_faint,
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
        theme.text_muted,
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
    if app.grid {
        let area_w = w - if app.info { INFO_W } else { 0.0 };
        for i in 0..app.items.len() {
            if grid_cell(app, area_w, i).contains(pt) {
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
    for (i, r) in filmstrip_rects(app, w - if app.info { INFO_W } else { 0.0 }, h) {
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

fn key(app: &mut App, key: Key, ctrl: bool, vp: Rect) -> bool {
    // Returns true to quit.
    match key {
        Key::Escape => {
            if app.grid {
                app.grid = false;
            } else if !app.chrome {
                app.chrome = true;
            } else if app.info {
                app.info = false;
            }
        }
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
            'i' => app.do_action(Action::Info, vp),
            'r' => app.do_action(Action::Rotate, vp),
            't' => app.do_action(Action::Theme, vp),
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
