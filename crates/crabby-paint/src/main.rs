//! Crabby Paint — lightweight raster drawing on the Crabby UI
//! engine (own platform/render/text/theme crates, no
//! frameworks, no new dependencies, no emojis: icons are drawn
//! vector shapes).
//!
//!   crabby-paint [--theme light|dark|glass] [--demo]
//!                [--open PATH]
//!   crabby-paint --render out.png   (headless screenshot)
//! Env equivalents: CRABBY_PAINT_THEME / _RENDER.
//!
//! Honest limits, labelled in the window: single layer, no
//! text/selection tool, eraser paints the background colour,
//! PNG export is stored-deflate (valid but large).

mod chrome;

use std::path::PathBuf;
use std::time::Duration;

use chrome::{Btn, Hits, Pal, Text, CRAB, STATUS_H, TITLE_H};
use crabby_paint::canvas::{decode_to_canvas, demo_artwork, encode_bmp, Canvas, History};
use crabby_paint::encode_png_argb;
use crabby_paint::png::encode_png_rgba;
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key as PKey, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::ThemeKind;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Pencil,
    Brush,
    Eraser,
    Fill,
    Line,
    Rect,
    Ellipse,
    Picker,
}

impl Tool {
    fn label(self) -> &'static str {
        match self {
            Tool::Pencil => "Pencil",
            Tool::Brush => "Brush",
            Tool::Eraser => "Eraser",
            Tool::Fill => "Fill",
            Tool::Line => "Line",
            Tool::Rect => "Rectangle",
            Tool::Ellipse => "Ellipse",
            Tool::Picker => "Picker",
        }
    }
    fn is_shape(self) -> bool {
        matches!(self, Tool::Line | Tool::Rect | Tool::Ellipse)
    }
}

const TOOLS: [Tool; 8] = [
    Tool::Pencil,
    Tool::Brush,
    Tool::Eraser,
    Tool::Fill,
    Tool::Line,
    Tool::Rect,
    Tool::Ellipse,
    Tool::Picker,
];

const PALETTE: [u32; 30] = [
    0xff00_0000,
    0xff3a_3a3a,
    0xff6b_7280,
    0xffb6_bec9,
    0xffe5_e7eb,
    0xffff_ffff,
    0xff7f_1d1d,
    0xffc0_392b,
    0xffe4_572e,
    0xfff0_6423,
    0xfff2_a541,
    0xfff2_c14e,
    0xff7a_4a2b,
    0xffb0_7d4f,
    0xffe3_d3ae,
    0xfff3_e5cf,
    0xffd1_66,
    0xfff7_c948,
    0xff1f_7a4d,
    0xff3e_7c4f,
    0xff7f_b069,
    0xffa7_c957,
    0xff2e_6f6a,
    0xff17_a398,
    0xff10_243e,
    0xff1d_4e89,
    0xff2e_86ab,
    0xff6f_b7d6,
    0xffbf_e3f0,
    0xff7c_3aed,
];

const SIZES: [(u32, u32); 5] = [
    (960, 640),
    (1280, 720),
    (800, 600),
    (640, 640),
    (1024, 1024),
];
const BACKGROUND: u32 = 0xffff_ffff;

struct App {
    kind: ThemeKind,
    hover: Point,
    hits: Hits,
    status: String,
    demo: bool,
    canvas: Canvas,
    history: History,
    tool: Tool,
    color: u32,
    recent: Vec<u32>,
    brush_radius: f32,
    soft_brush: bool,
    fill_shapes: bool,
    zoom: f32, // multiplier on fit scale
    path: String,
    focus_path: bool,
    focus_hex: bool,
    hex_text: String,
    size_index: usize,
    // Pointer state (canvas coordinates).
    drawing: bool,
    last_point: Option<(f32, f32)>,
    shape_start: Option<(f32, f32)>,
    shape_end: Option<(f32, f32)>,
    cursor_canvas: Option<(i32, i32)>,
    // Last drawn canvas destination, for pointer mapping.
    canvas_dest: Rect,
    canvas_scale: f32,
}

impl App {
    fn new(kind: ThemeKind, demo: bool) -> Self {
        Self {
            kind,
            hover: Point::new(-10.0, -10.0),
            hits: Hits::default(),
            status: if demo {
                "Demo artwork drawn with the canvas primitives. Pick a tool and draw.".into()
            } else {
                "Blank canvas. Pick a tool and draw; Save PNG writes the path on the right.".into()
            },
            demo,
            canvas: if demo {
                demo_artwork()
            } else {
                Canvas::new(960, 640, BACKGROUND)
            },
            history: History::default(),
            tool: Tool::Brush,
            color: 0xfff0_6423,
            recent: Vec::new(),
            brush_radius: 7.0,
            soft_brush: true,
            fill_shapes: false,
            zoom: 1.0,
            path: "crabby-paint.png".into(),
            focus_path: false,
            focus_hex: false,
            hex_text: String::new(),
            size_index: 0,
            drawing: false,
            last_point: None,
            shape_start: None,
            shape_end: None,
            cursor_canvas: None,
            canvas_dest: Rect::ZERO,
            canvas_scale: 1.0,
        }
    }

    fn set_color(&mut self, color: u32) {
        self.color = color;
        self.recent.retain(|c| *c != color);
        self.recent.insert(0, color);
        self.recent.truncate(8);
    }

    fn to_canvas(&self, pt: Point) -> Option<(f32, f32)> {
        if !self.canvas_dest.contains(pt) || self.canvas_scale <= 0.0 {
            return None;
        }
        Some((
            (pt.x - self.canvas_dest.x()) / self.canvas_scale,
            (pt.y - self.canvas_dest.y()) / self.canvas_scale,
        ))
    }

    fn pointer_down(&mut self, pt: Point) {
        if let Some((cx, cy)) = self.to_canvas(pt) {
            self.focus_path = false;
            self.focus_hex = false;
            match self.tool {
                Tool::Picker => {
                    if let Some(px) = self.canvas.get(cx as i32, cy as i32) {
                        self.set_color(px | 0xff00_0000);
                        self.status = format!("Picked #{:06x}.", px & 0xffffff);
                    }
                }
                Tool::Fill => {
                    self.history.push(&self.canvas);
                    let changed = self.canvas.flood_fill(cx as i32, cy as i32, self.color, 24);
                    self.status = format!("Filled {changed} pixels.");
                }
                Tool::Pencil | Tool::Brush | Tool::Eraser => {
                    self.history.push(&self.canvas);
                    self.drawing = true;
                    self.last_point = Some((cx, cy));
                    self.stamp_at(cx, cy);
                }
                Tool::Line | Tool::Rect | Tool::Ellipse => {
                    self.drawing = true;
                    self.shape_start = Some((cx, cy));
                    self.shape_end = Some((cx, cy));
                }
            }
            return;
        }
        let Some(id) = self.hits.hit(pt).map(str::to_string) else {
            self.focus_path = false;
            self.focus_hex = false;
            return;
        };
        self.activate(&id);
    }

    fn stamp_at(&mut self, cx: f32, cy: f32) {
        let (radius, color, hardness) = match self.tool {
            Tool::Pencil => (1.2, self.color, 1.0),
            Tool::Eraser => (self.brush_radius, BACKGROUND, 1.0),
            _ => (
                self.brush_radius,
                self.color,
                if self.soft_brush { 0.25 } else { 0.95 },
            ),
        };
        self.canvas.stamp(cx, cy, radius, color, hardness);
    }

    fn pointer_move(&mut self, pt: Point) {
        self.hover = pt;
        self.cursor_canvas = self.to_canvas(pt).map(|(x, y)| (x as i32, y as i32));
        if !self.drawing {
            return;
        }
        // Allow drawing slightly outside the dest rect by clamping.
        let cx = ((pt.x - self.canvas_dest.x()) / self.canvas_scale)
            .clamp(0.0, self.canvas.width as f32 - 1.0);
        let cy = ((pt.y - self.canvas_dest.y()) / self.canvas_scale)
            .clamp(0.0, self.canvas.height as f32 - 1.0);
        match self.tool {
            Tool::Pencil | Tool::Brush | Tool::Eraser => {
                if let Some((lx, ly)) = self.last_point {
                    let (radius, color, hardness) = match self.tool {
                        Tool::Pencil => (1.2, self.color, 1.0),
                        Tool::Eraser => (self.brush_radius, BACKGROUND, 1.0),
                        _ => (
                            self.brush_radius,
                            self.color,
                            if self.soft_brush { 0.25 } else { 0.95 },
                        ),
                    };
                    self.canvas.stroke(lx, ly, cx, cy, radius, color, hardness);
                }
                self.last_point = Some((cx, cy));
            }
            Tool::Line | Tool::Rect | Tool::Ellipse => {
                self.shape_end = Some((cx, cy));
            }
            _ => {}
        }
    }

    fn pointer_up(&mut self) {
        if self.drawing && self.tool.is_shape() {
            if let (Some((sx, sy)), Some((ex, ey))) = (self.shape_start, self.shape_end) {
                self.history.push(&self.canvas);
                let width = (self.brush_radius * 0.7).max(1.5);
                match self.tool {
                    Tool::Line => self.canvas.line_shape(sx, sy, ex, ey, width, self.color),
                    Tool::Rect => self.canvas.rect_shape(
                        sx as i32,
                        sy as i32,
                        ex as i32,
                        ey as i32,
                        width,
                        self.color,
                        self.fill_shapes,
                    ),
                    Tool::Ellipse => self.canvas.ellipse_shape(
                        sx as i32,
                        sy as i32,
                        ex as i32,
                        ey as i32,
                        width,
                        self.color,
                        self.fill_shapes,
                    ),
                    _ => {}
                }
                self.status = format!("{} drawn.", self.tool.label());
            }
        }
        self.drawing = false;
        self.last_point = None;
        self.shape_start = None;
        self.shape_end = None;
    }

    fn activate(&mut self, id: &str) {
        if let Some(name) = id.strip_prefix("theme:") {
            if let Some(k) = chrome::theme_from_str(name) {
                self.kind = k;
                self.status = format!("{} theme", chrome::theme_name(k));
            }
            return;
        }
        if let Some(n) = id.strip_prefix("tool:") {
            if let Ok(i) = n.parse::<usize>() {
                if let Some(tool) = TOOLS.get(i) {
                    self.tool = *tool;
                    self.status = match tool {
                        Tool::Eraser => {
                            "Eraser paints the background colour (single layer).".into()
                        }
                        Tool::Fill => "Fill: click a region to flood-fill it.".into(),
                        Tool::Picker => "Picker: click the canvas to sample a colour.".into(),
                        _ => format!("{} tool.", tool.label()),
                    };
                }
            }
            return;
        }
        if let Some(n) = id.strip_prefix("color:") {
            if let Ok(i) = n.parse::<usize>() {
                if let Some(c) = PALETTE.get(i) {
                    self.set_color(*c);
                }
            }
            return;
        }
        if let Some(n) = id.strip_prefix("recent:") {
            if let Ok(i) = n.parse::<usize>() {
                if let Some(c) = self.recent.get(i).copied() {
                    self.set_color(c);
                }
            }
            return;
        }
        if let Some(n) = id.strip_prefix("brush:") {
            if let Ok(r) = n.parse::<f32>() {
                self.brush_radius = r.clamp(1.0, 48.0);
            }
            return;
        }
        match id {
            "soft-toggle" => {
                self.soft_brush = !self.soft_brush;
                self.status = if self.soft_brush {
                    "Soft brush edge.".into()
                } else {
                    "Hard brush edge.".into()
                };
            }
            "fill-toggle" => {
                self.fill_shapes = !self.fill_shapes;
                self.status = if self.fill_shapes {
                    "Shapes will be filled.".into()
                } else {
                    "Shapes will be outlines.".into()
                };
            }
            "undo" => {
                if self.history.undo(&mut self.canvas) {
                    self.status = "Undone.".into();
                }
            }
            "redo" => {
                if self.history.redo(&mut self.canvas) {
                    self.status = "Redone.".into();
                }
            }
            "new" => {
                self.size_index = (self.size_index + 1) % SIZES.len();
                let (w, h) = SIZES[self.size_index];
                self.history.push(&self.canvas);
                self.canvas = Canvas::new(w, h, BACKGROUND);
                self.zoom = 1.0;
                self.status = format!("New blank canvas {w} x {h} (undo restores the old one).");
            }
            "clear" => {
                self.history.push(&self.canvas);
                self.canvas.clear(BACKGROUND);
                self.status = "Canvas cleared (undoable).".into();
            }
            "flip-h" => self.filter("Flipped horizontally", |c| c.flip_horizontal()),
            "flip-v" => self.filter("Flipped vertically", |c| c.flip_vertical()),
            "rotate" => self.filter("Rotated 90 degrees", |c| c.rotate_90_cw()),
            "invert" => self.filter("Colours inverted", |c| c.invert()),
            "gray" => self.filter("Converted to grayscale", |c| c.grayscale()),
            "blur" => self.filter("Blur applied", |c| c.blur()),
            "open" => self.open_path(),
            "save-png" => self.save_path("png"),
            "save-bmp" => self.save_path("bmp"),
            "zoom-in" => self.zoom = (self.zoom * 1.25).min(8.0),
            "zoom-out" => self.zoom = (self.zoom / 1.25).max(0.1),
            "zoom-fit" => self.zoom = 1.0,
            "path-field" => {
                self.focus_path = true;
                self.focus_hex = false;
            }
            "hex-field" => {
                self.focus_hex = true;
                self.focus_path = false;
                self.hex_text = format!("#{:06x}", self.color & 0xffffff);
            }
            _ => {}
        }
    }

    fn filter(&mut self, done: &str, f: impl FnOnce(&mut Canvas)) {
        self.history.push(&self.canvas);
        f(&mut self.canvas);
        self.status = format!("{done} (undoable).");
    }

    fn open_path(&mut self) {
        let path = PathBuf::from(self.path.trim());
        match std::fs::read(&path) {
            Ok(bytes) => match decode_to_canvas(&bytes) {
                Ok(canvas) => {
                    self.history.push(&self.canvas);
                    self.status = format!(
                        "Opened {} ({} x {}).",
                        path.display(),
                        canvas.width,
                        canvas.height
                    );
                    self.canvas = canvas;
                    self.zoom = 1.0;
                }
                Err(e) => self.status = format!("Open failed: {e}"),
            },
            Err(e) => self.status = format!("Open failed: cannot read {}: {e}", path.display()),
        }
    }

    fn save_path(&mut self, ext: &str) {
        let mut path = PathBuf::from(self.path.trim());
        path.set_extension(ext);
        let bytes = if ext == "png" {
            encode_png_rgba(&self.canvas.pixels, self.canvas.width, self.canvas.height)
        } else {
            encode_bmp(&self.canvas)
        };
        match std::fs::write(&path, &bytes) {
            Ok(()) => {
                self.path = path.display().to_string();
                self.status = if ext == "png" {
                    format!(
                        "Saved {} ({} KB; stored-deflate PNG, valid but uncompressed).",
                        path.display(),
                        bytes.len() / 1024
                    )
                } else {
                    format!("Saved {} ({} KB).", path.display(), bytes.len() / 1024)
                };
            }
            Err(e) => self.status = format!("Save failed: cannot write {}: {e}", path.display()),
        }
    }

    fn apply_hex(&mut self) {
        let text = self.hex_text.trim().trim_start_matches('#').to_string();
        if text.len() == 6 {
            if let Ok(v) = u32::from_str_radix(&text, 16) {
                self.set_color(0xff00_0000 | v);
                self.status = format!("Colour #{text}.");
                return;
            }
        }
        self.status = "Hex colour needs 6 digits, e.g. #f06423.".into();
    }
}

// ---------- drawing ----------

fn tool_icon(p: &mut Painter, tool: Tool, c: Point, color: Color) {
    let (x, y) = (c.x, c.y);
    match tool {
        Tool::Pencil => {
            p.line(
                Point::new(x - 7.0, y + 7.0),
                Point::new(x + 5.0, y - 5.0),
                3.5,
                color,
            );
            p.polygon(
                &[
                    Point::new(x + 3.0, y - 8.0),
                    Point::new(x + 8.0, y - 3.0),
                    Point::new(x + 5.0, y - 5.0),
                ],
                color,
            );
            p.circle(Point::new(x - 7.0, y + 7.0), 1.8, color);
        }
        Tool::Brush => {
            p.line(
                Point::new(x + 7.0, y - 8.0),
                Point::new(x - 2.0, y + 1.0),
                4.0,
                color,
            );
            p.polygon(
                &[
                    Point::new(x - 2.0, y + 1.0),
                    Point::new(x - 8.0, y + 8.0),
                    Point::new(x + 1.0, y + 6.0),
                ],
                color,
            );
        }
        Tool::Eraser => {
            p.polygon(
                &[
                    Point::new(x - 8.0, y + 3.0),
                    Point::new(x + 1.0, y - 7.0),
                    Point::new(x + 8.0, y - 1.0),
                    Point::new(x + 2.0, y + 6.0),
                    Point::new(x - 4.0, y + 6.0),
                ],
                color,
            );
            p.line(
                Point::new(x - 8.0, y + 9.0),
                Point::new(x + 8.0, y + 9.0),
                2.0,
                color,
            );
        }
        Tool::Fill => {
            p.polygon(
                &[
                    Point::new(x - 8.0, y - 2.0),
                    Point::new(x - 1.0, y - 8.0),
                    Point::new(x + 6.0, y - 1.0),
                    Point::new(x - 1.0, y + 6.0),
                ],
                color,
            );
            p.circle(Point::new(x + 6.0, y + 6.0), 3.0, color);
        }
        Tool::Line => {
            p.line(
                Point::new(x - 8.0, y + 8.0),
                Point::new(x + 8.0, y - 8.0),
                3.0,
                color,
            );
            p.circle(Point::new(x - 8.0, y + 8.0), 2.4, color);
            p.circle(Point::new(x + 8.0, y - 8.0), 2.4, color);
        }
        Tool::Rect => {
            p.border(Rect::new(x - 8.0, y - 6.0, 16.0, 12.0), 1.0, 2.6, color);
        }
        Tool::Ellipse => {
            p.circle_border(c, 8.0, 2.6, color);
        }
        Tool::Picker => {
            p.line(
                Point::new(x + 6.0, y - 8.0),
                Point::new(x - 3.0, y + 3.0),
                4.5,
                color,
            );
            p.line(
                Point::new(x - 3.0, y + 3.0),
                Point::new(x - 7.0, y + 8.0),
                2.2,
                color,
            );
            p.circle(Point::new(x + 7.0, y - 7.0), 3.2, color);
        }
    }
}

fn draw(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let pal = chrome::palette(app.kind);
    let glass = app.kind == ThemeKind::Glass;
    app.hits.clear();

    // Layout regions.
    let toolbar_y = TITLE_H + 10.0;
    let content_y = toolbar_y + 50.0;
    let content_h = h - STATUS_H - content_y - 12.0;
    let tools_w = 104.0;
    let palette_w = 208.0;
    let canvas_area = Rect::new(
        16.0 + tools_w + 12.0,
        content_y,
        w - 32.0 - tools_w - palette_w - 24.0,
        content_h,
    );

    {
        let mut p = Painter::new(fb);
        p.set_scale(scale);
        chrome::draw_background(&mut p, w, h, app.kind, &pal);
        chrome::draw_titlebar(
            text,
            &mut p,
            w,
            "Crabby Paint",
            "Single-layer raster drawing",
            app.kind,
            &pal,
            &mut app.hits,
        );
        draw_toolbar(app, text, &mut p, toolbar_y, w, &pal);
        draw_tools(
            app, text, &mut p, 16.0, content_y, tools_w, content_h, &pal, glass,
        );
        draw_palette(
            app,
            text,
            &mut p,
            w - 16.0 - palette_w,
            content_y,
            palette_w,
            content_h,
            &pal,
            glass,
        );
        // Canvas backdrop panel + checkerboard (transparency).
        chrome::card(&mut p, canvas_area, &pal, glass);
        let fit = (canvas_area.width() - 32.0) / app.canvas.width as f32;
        let fit = fit.min((canvas_area.height() - 64.0) / app.canvas.height as f32);
        let cs = (fit * app.zoom).max(0.02);
        let dest_w = app.canvas.width as f32 * cs;
        let dest_h = app.canvas.height as f32 * cs;
        let dest = Rect::new(
            canvas_area.x() + (canvas_area.width() - dest_w) / 2.0,
            canvas_area.y() + (canvas_area.height() - 36.0 - dest_h) / 2.0,
            dest_w,
            dest_h,
        );
        app.canvas_dest = dest;
        app.canvas_scale = cs;
        p.shadow(
            dest,
            4.0,
            Point::new(0.0, 3.0),
            10.0,
            Color::BLACK.with_alpha(50),
        );
        // Checkerboard under the canvas.
        let cell: f32 = 12.0;
        let mut yy = dest.y();
        let mut row = 0;
        while yy < dest.y() + dest.height() {
            let mut xx = dest.x();
            let mut col = 0;
            while xx < dest.x() + dest.width() {
                let shade = if (row + col) % 2 == 0 {
                    Color::WHITE
                } else {
                    chrome::hex(0xd8dee6)
                };
                p.fill_rect(
                    Rect::new(
                        xx,
                        yy,
                        cell.min(dest.x() + dest.width() - xx),
                        cell.min(dest.y() + dest.height() - yy),
                    ),
                    shade,
                );
                xx += cell;
                col += 1;
            }
            yy += cell;
            row += 1;
        }
    }

    // Blit canvas pixels (nearest neighbour, alpha over checker).
    blit_canvas(app, fb, scale);

    {
        let mut p = Painter::new(fb);
        p.set_scale(scale);
        p.border(app.canvas_dest, 2.0, 1.0, pal.border);
        // Shape preview.
        if app.drawing && app.tool.is_shape() {
            if let (Some((sx, sy)), Some((ex, ey))) = (app.shape_start, app.shape_end) {
                let to_dest = |cx: f32, cy: f32| {
                    Point::new(
                        app.canvas_dest.x() + cx * app.canvas_scale,
                        app.canvas_dest.y() + cy * app.canvas_scale,
                    )
                };
                let a = to_dest(sx, sy);
                let b = to_dest(ex, ey);
                let preview = Color::from_argb_u32(app.color).with_alpha(190);
                match app.tool {
                    Tool::Line => p.line(a, b, 2.5, preview),
                    Tool::Rect => {
                        let r = Rect::from_corners(a, b);
                        if app.fill_shapes {
                            p.fill_rect(r, preview);
                        } else {
                            p.border(r, 0.0, 2.5, preview);
                        }
                    }
                    Tool::Ellipse => {
                        let center = Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                        let rx = (a.x - b.x).abs() / 2.0;
                        let ry = (a.y - b.y).abs() / 2.0;
                        if app.fill_shapes {
                            // Approximate with stacked lines.
                            let steps = (ry * 2.0).ceil().max(1.0) as i32;
                            for i in 0..=steps {
                                let t = i as f32 / steps as f32 * 2.0 - 1.0;
                                let half = rx * (1.0 - t * t).max(0.0).sqrt();
                                p.line(
                                    Point::new(center.x - half, center.y + t * ry),
                                    Point::new(center.x + half, center.y + t * ry),
                                    1.6,
                                    preview,
                                );
                            }
                        } else {
                            let steps = 64;
                            let mut prev: Option<Point> = None;
                            for i in 0..=steps {
                                let ang = i as f32 / steps as f32 * std::f32::consts::TAU;
                                let pt = Point::new(
                                    center.x + ang.cos() * rx,
                                    center.y + ang.sin() * ry,
                                );
                                if let Some(prev) = prev {
                                    p.line(prev, pt, 2.5, preview);
                                }
                                prev = Some(pt);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Brush cursor ring.
        if let Some((cx, cy)) = app.cursor_canvas {
            if matches!(app.tool, Tool::Brush | Tool::Eraser) {
                let center = Point::new(
                    app.canvas_dest.x() + (cx as f32 + 0.5) * app.canvas_scale,
                    app.canvas_dest.y() + (cy as f32 + 0.5) * app.canvas_scale,
                );
                p.circle_border(
                    center,
                    (app.brush_radius * app.canvas_scale).max(2.0),
                    1.4,
                    CRAB.with_alpha(200),
                );
            }
        }
        // Zoom controls under the canvas.
        let zy = canvas_area.y() + canvas_area.height() - 40.0;
        let mut zx = canvas_area.x() + 14.0;
        for (label, id) in [("-", "zoom-out"), ("Fit", "zoom-fit"), ("+", "zoom-in")] {
            let bw = if label == "Fit" { 52.0 } else { 38.0 };
            let r = Rect::new(zx, zy, bw, 30.0);
            chrome::button(
                text,
                &mut p,
                r,
                label,
                Btn::Normal,
                &pal,
                r.contains(app.hover),
                14.0,
            );
            app.hits.push(r, id);
            zx += bw + 8.0;
        }
        let pct = format!("{:.0}%", app.canvas_scale * 100.0);
        text.draw(&mut p, &pct, zx + 4.0, zy + 20.0, 13.0, pal.muted);
        let dims = format!("{} x {} px", app.canvas.width, app.canvas.height);
        text.draw_right(
            &mut p,
            &dims,
            canvas_area.x() + canvas_area.width() - 14.0,
            zy + 20.0,
            13.0,
            pal.muted,
            false,
        );
        if app.demo {
            let label = "DEMO ARTWORK";
            let cw = text.width(label, 11.0) + 18.0;
            let r = Rect::new(canvas_area.x() + 14.0, canvas_area.y() + 12.0, cw, 22.0);
            p.rounded_rect(r, 11.0, CRAB.with_alpha(40));
            p.border(r, 11.0, 1.0, CRAB.with_alpha(160));
            text.draw_center(
                &mut p,
                label,
                r.x() + cw / 2.0,
                canvas_area.y() + 27.0,
                11.0,
                CRAB,
                true,
            );
        }
        let cursor = app
            .cursor_canvas
            .map(|(x, y)| format!("  ·  {x}, {y}"))
            .unwrap_or_default();
        let right = format!(
            "{}  ·  #{:06x}{}",
            app.tool.label(),
            app.color & 0xffffff,
            cursor
        );
        chrome::draw_statusbar(
            text,
            &mut p,
            w,
            h,
            &app.status.clone(),
            &right,
            app.kind,
            &pal,
        );
    }
}

fn blit_canvas(app: &App, fb: &mut Framebuffer, scale: f32) {
    let dest = app.canvas_dest;
    let (fb_w, fb_h) = (fb.width() as i32, fb.height() as i32);
    let x0 = (dest.x() * scale).round() as i32;
    let y0 = (dest.y() * scale).round() as i32;
    let x1 = ((dest.x() + dest.width()) * scale).round() as i32;
    let y1 = ((dest.y() + dest.height()) * scale).round() as i32;
    let pixels = fb.pixels_mut();
    for dy in y0.max(0)..y1.min(fb_h) {
        let cy = (((dy as f32 / scale) - dest.y()) / app.canvas_scale) as i32;
        if cy < 0 || cy >= app.canvas.height as i32 {
            continue;
        }
        for dx in x0.max(0)..x1.min(fb_w) {
            let cx = (((dx as f32 / scale) - dest.x()) / app.canvas_scale) as i32;
            if cx < 0 || cx >= app.canvas.width as i32 {
                continue;
            }
            let src = app.canvas.pixels[(cy as u32 * app.canvas.width + cx as u32) as usize];
            let i = (dy * fb_w + dx) as usize;
            pixels[i] = crabby_paint::blend_over(pixels[i], src);
        }
    }
}

fn draw_toolbar(app: &mut App, text: &Text, p: &mut Painter, y: f32, w: f32, pal: &Pal) {
    let buttons: [(&str, &str, Btn); 12] = [
        ("New", "new", Btn::Normal),
        ("Open", "open", Btn::Normal),
        ("Save PNG", "save-png", Btn::Accent),
        ("Save BMP", "save-bmp", Btn::Normal),
        ("Undo", "undo", Btn::Normal),
        ("Redo", "redo", Btn::Normal),
        ("Flip H", "flip-h", Btn::Ghost),
        ("Flip V", "flip-v", Btn::Ghost),
        ("Rotate", "rotate", Btn::Ghost),
        ("Invert", "invert", Btn::Ghost),
        ("Gray", "gray", Btn::Ghost),
        ("Blur", "blur", Btn::Ghost),
    ];
    let mut x = 16.0;
    for (label, id, style) in buttons {
        let bw = text.width(label, 13.0) + 24.0;
        let r = Rect::new(x, y, bw, 38.0);
        let style = match id {
            "undo" if !app.history.can_undo() => Btn::Disabled,
            "redo" if !app.history.can_redo() => Btn::Disabled,
            _ => style,
        };
        chrome::button(text, p, r, label, style, pal, r.contains(app.hover), 13.0);
        app.hits.push(r, id);
        x += bw + 7.0;
    }
    // Path field fills the rest.
    let field = Rect::new(x + 6.0, y, (w - 16.0 - x - 6.0).max(80.0), 38.0);
    p.rounded_rect(field, 9.0, pal.field);
    p.border(
        field,
        9.0,
        if app.focus_path { 1.8 } else { 1.0 },
        if app.focus_path { CRAB } else { pal.border },
    );
    let shown = text.fit(&app.path.clone(), 13.0, field.width() - 24.0);
    text.draw(p, &shown, field.x() + 12.0, y + 24.0, 13.0, pal.ink);
    app.hits.push(field, "path-field");
}

#[allow(clippy::too_many_arguments)]
fn draw_tools(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    let panel = Rect::new(x, y, w, h);
    chrome::card(p, panel, pal, glass);
    let mut cy = y + 12.0;
    for (i, tool) in TOOLS.iter().enumerate() {
        let r = Rect::new(x + 10.0, cy, w - 20.0, 46.0);
        let active = *tool == app.tool;
        if active {
            p.rounded_rect(r, 10.0, pal.card_sel);
            p.border(r, 10.0, 1.6, CRAB);
        } else if r.contains(app.hover) {
            p.rounded_rect(r, 10.0, pal.chip);
        }
        tool_icon(
            p,
            *tool,
            Point::new(x + w / 2.0, cy + 17.0),
            if active { CRAB } else { pal.muted },
        );
        text.draw_center(
            p,
            tool.label(),
            x + w / 2.0,
            cy + 40.0,
            11.5,
            if active { pal.ink } else { pal.muted },
            active,
        );
        app.hits.push(r, format!("tool:{i}"));
        cy += 50.0;
    }
    cy += 4.0;
    // Fill-shapes + soft-brush toggles.
    for (label, id, on) in [
        ("Fill shapes", "fill-toggle", app.fill_shapes),
        ("Soft brush", "soft-toggle", app.soft_brush),
    ] {
        let r = Rect::new(x + 10.0, cy, w - 20.0, 34.0);
        chrome::button(
            text,
            p,
            r,
            label,
            if on { Btn::Selected } else { Btn::Normal },
            pal,
            r.contains(app.hover),
            12.0,
        );
        app.hits.push(r, id);
        cy += 42.0;
    }
    // Brush size presets.
    text.draw(p, "Brush size", x + 12.0, cy + 14.0, 12.0, pal.muted);
    cy += 24.0;
    for (i, radius) in [2.0f32, 4.0, 7.0, 12.0, 20.0, 32.0].iter().enumerate() {
        let col = i % 3;
        let row = i / 3;
        let cell = (w - 20.0 - 12.0) / 3.0;
        let r = Rect::new(
            x + 10.0 + col as f32 * (cell + 6.0),
            cy + row as f32 * 40.0,
            cell,
            34.0,
        );
        let active = (app.brush_radius - radius).abs() < 0.1;
        if active {
            p.rounded_rect(r, 8.0, pal.card_sel);
            p.border(r, 8.0, 1.4, CRAB);
        } else if r.contains(app.hover) {
            p.rounded_rect(r, 8.0, pal.chip);
        }
        p.circle(
            Point::new(r.x() + cell / 2.0, r.y() + 17.0),
            (radius * 0.42).clamp(1.5, 13.0),
            if active { CRAB } else { pal.muted },
        );
        app.hits.push(r, format!("brush:{radius}"));
    }
    text.draw_center(
        p,
        &format!("{} px", (app.brush_radius * 2.0) as i32),
        x + w / 2.0,
        cy + 96.0,
        12.0,
        pal.muted,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_palette(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    let panel = Rect::new(x, y, w, h);
    chrome::card(p, panel, pal, glass);
    chrome::heading(text, p, "Colour", x + 16.0, y + 30.0, pal);
    // Current colour + hex field.
    let swatch = Rect::new(x + 16.0, y + 44.0, 56.0, 44.0);
    p.rounded_rect(swatch, 9.0, Color::from_argb_u32(app.color));
    p.border(swatch, 9.0, 1.0, pal.border);
    let field = Rect::new(x + 84.0, y + 44.0, w - 100.0, 44.0);
    p.rounded_rect(field, 9.0, pal.field);
    p.border(
        field,
        9.0,
        if app.focus_hex { 1.8 } else { 1.0 },
        if app.focus_hex { CRAB } else { pal.border },
    );
    let shown = if app.focus_hex {
        app.hex_text.clone()
    } else {
        format!("#{:06x}", app.color & 0xffffff)
    };
    text.draw(p, &shown, field.x() + 12.0, y + 71.0, 15.0, pal.ink);
    app.hits.push(field, "hex-field");
    text.draw(
        p,
        "Click hex to type a colour",
        x + 16.0,
        y + 108.0,
        11.5,
        pal.faint,
    );

    // Palette grid.
    let cols = 6;
    let cell = (w - 32.0 - (cols as f32 - 1.0) * 7.0) / cols as f32;
    let gy = y + 122.0;
    for (i, color) in PALETTE.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let r = Rect::new(
            x + 16.0 + col as f32 * (cell + 7.0),
            gy + row as f32 * (cell + 7.0),
            cell,
            cell,
        );
        p.rounded_rect(r, 7.0, Color::from_argb_u32(*color));
        if *color == app.color {
            p.border(r, 7.0, 2.2, CRAB);
        } else {
            p.border(r, 7.0, 1.0, pal.border);
        }
        app.hits.push(r, format!("color:{i}"));
    }
    let ry = gy + 5.0 * (cell + 7.0) + 14.0;
    chrome::heading(text, p, "Recent", x + 16.0, ry + 14.0, pal);
    if app.recent.is_empty() {
        text.draw(
            p,
            "Colours you pick land here.",
            x + 16.0,
            ry + 40.0,
            12.0,
            pal.faint,
        );
    } else {
        for (i, color) in app.recent.iter().enumerate() {
            let r = Rect::new(x + 16.0 + i as f32 * (cell + 7.0), ry + 26.0, cell, cell);
            if r.x() + cell > x + w - 10.0 {
                break;
            }
            p.rounded_rect(r, 7.0, Color::from_argb_u32(*color));
            p.border(r, 7.0, 1.0, pal.border);
            app.hits.push(r, format!("recent:{i}"));
        }
    }
    let note_y = y + h - 92.0;
    let lines = text.wrap(
        "Single layer. Eraser paints the background colour. PNG export is uncompressed (large files).",
        12.0,
        w - 32.0,
        5,
    );
    for (i, line) in lines.iter().enumerate() {
        text.draw(p, line, x + 16.0, note_y + i as f32 * 17.0, 12.0, pal.faint);
    }
}

// ---------- args + main ----------

struct Args {
    theme: Option<ThemeKind>,
    render: Option<String>,
    demo: bool,
    help: bool,
    open: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        theme: None,
        render: None,
        demo: false,
        help: false,
        open: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (arg.clone(), None),
        };
        let value =
            |it: &mut std::iter::Skip<std::env::Args>, name: &str| -> Result<String, String> {
                inline
                    .clone()
                    .or_else(|| it.next())
                    .ok_or_else(|| format!("{name} needs a value"))
            };
        match key.as_str() {
            "--help" | "-h" => a.help = true,
            "--demo" => a.demo = true,
            "--theme" => {
                let v = value(&mut it, "--theme")?;
                a.theme = Some(
                    chrome::theme_from_str(&v)
                        .ok_or_else(|| format!("unknown theme {v:?} (light|dark|glass)"))?,
                );
            }
            "--render" => a.render = Some(value(&mut it, "--render")?),
            "--open" => a.open = Some(value(&mut it, "--open")?),
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

const HELP: &str = "\
Crabby Paint — lightweight raster drawing

Usage: crabby-paint [--theme light|dark|glass] [--demo]
                    [--open PATH] [--render out.png]

  --theme <name>   Start in Light, Dark or Glass (default: light;
                   env CRABBY_PAINT_THEME works too)
  --demo           Seeded demo artwork, labelled
  --open <path>    Open an image file (PNG/JPEG/GIF/WebP/BMP
                   via the engine decoder)
  --render <path>  Render one frame headlessly to a PNG and exit
                   (demo artwork; env CRABBY_PAINT_RENDER too)
  --help           This text

Tools: pencil, brush, eraser, fill, line, rectangle, ellipse,
picker. Ctrl+Z undo, Ctrl+Y redo, Ctrl+S save PNG, [ ] brush
size. Honest limits: single layer, no text/selection tool,
eraser paints the background colour, PNG export is
stored-deflate (valid but large).
";

fn main() {
    platform::enable_dpi_awareness();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-paint: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{HELP}");
        return;
    }
    let kind = args
        .theme
        .or_else(|| {
            std::env::var("CRABBY_PAINT_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let render = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_PAINT_RENDER").ok());
    let demo = (args.demo || render.is_some()) && args.open.is_none();
    let mut app = App::new(kind, demo);
    if let Some(open) = &args.open {
        app.path = open.clone();
        app.open_path();
    }
    let text = Text::load();

    if let Some(path) = render {
        let (w, h) = (1280u32, 820u32);
        let mut fb = Framebuffer::new(w, h);
        draw(&mut app, &text, &mut fb, w as f32, h as f32, 1.0);
        let png = encode_png_argb(fb.pixels(), w, h);
        if let Some(parent) = PathBuf::from(&path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(&path, png).expect("write screenshot png");
        println!("rendered {path} ({w}x{h})");
        return;
    }

    let config = WindowConfig {
        title: "Crabby Paint".into(),
        width: 1220,
        height: 800,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-paint: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    let mut dirty = true;
    loop {
        match window.next_event(Duration::from_millis(120)) {
            Some(Event::Close) => break,
            Some(Event::Resize { width, height }) => {
                w = width;
                h = height;
                dirty = true;
            }
            Some(Event::MouseMove { x, y, .. }) => {
                app.pointer_move(Point::new(x as f32, y as f32));
                dirty = true;
            }
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => {
                app.pointer_down(Point::new(x as f32, y as f32));
                dirty = true;
            }
            Some(Event::MouseUp {
                button: MouseButton::Left,
                ..
            }) => {
                app.pointer_up();
                dirty = true;
            }
            Some(Event::Text(s)) => {
                if app.focus_path {
                    for c in s.chars() {
                        if !c.is_control() && app.path.len() < 240 {
                            app.path.push(c);
                        }
                    }
                } else if app.focus_hex {
                    for c in s.chars() {
                        if (c.is_ascii_hexdigit() || c == '#') && app.hex_text.len() < 7 {
                            app.hex_text.push(c);
                        }
                    }
                }
                dirty = true;
            }
            Some(Event::Key {
                key,
                pressed: true,
                modifiers,
            }) => {
                let primary = modifiers.primary();
                match key {
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'z') => {
                        app.activate("undo")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'y') => {
                        app.activate("redo")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'s') => {
                        app.activate("save-png")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'o') => {
                        app.activate("open")
                    }
                    PKey::Backspace if app.focus_path => {
                        app.path.pop();
                    }
                    PKey::Backspace if app.focus_hex => {
                        app.hex_text.pop();
                    }
                    PKey::Enter if app.focus_hex => {
                        app.apply_hex();
                        app.focus_hex = false;
                    }
                    PKey::Enter if app.focus_path => {
                        app.focus_path = false;
                        app.open_path();
                    }
                    PKey::Escape => {
                        app.focus_path = false;
                        app.focus_hex = false;
                    }
                    PKey::Char('[') if !app.focus_path && !app.focus_hex => {
                        app.brush_radius = (app.brush_radius / 1.4).max(1.0);
                    }
                    PKey::Char(']') if !app.focus_path && !app.focus_hex => {
                        app.brush_radius = (app.brush_radius * 1.4).min(48.0);
                    }
                    PKey::Char(c) if !app.focus_path && !app.focus_hex && !primary => {
                        let tool = match c.to_ascii_lowercase() {
                            'p' => Some(Tool::Pencil),
                            'b' => Some(Tool::Brush),
                            'e' => Some(Tool::Eraser),
                            'g' => Some(Tool::Fill),
                            'l' => Some(Tool::Line),
                            'r' => Some(Tool::Rect),
                            'o' => Some(Tool::Ellipse),
                            'i' => Some(Tool::Picker),
                            _ => None,
                        };
                        if let Some(tool) = tool {
                            app.tool = tool;
                            app.status = format!("{} tool.", tool.label());
                        }
                    }
                    _ => {}
                }
                dirty = true;
            }
            _ => {}
        }
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&mut app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
            dirty = false;
        }
    }
}
