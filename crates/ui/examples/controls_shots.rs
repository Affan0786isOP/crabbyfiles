//! Headless Light/Dark/Glass shots of the reusable controls
//! (progress, spinner, toggle, slider, segmented, scrollbar)
//! plus the painter primitives they build on (dash, arc,
//! gradients, checkerboard, focus ring). Output dir = argv[1].
//! PNG encoder: same stored-DEFLATE writer as a11y_demo_shots.

use std::path::PathBuf;

use foundation::{Color, Point, Rect};
use render::{DashPattern, Framebuffer, GradientStop, Painter};
use ui::controls::{
    ProgressBar, ProgressRing, Scrollbar, SegmentedControl, Slider, Spinner, ToggleSwitch,
};
use ui::Theme;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(kind);
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

fn encode_png(fb: &Framebuffer) -> Vec<u8> {
    let (w, h) = (fb.width(), fb.height());
    // Raw scanlines, filter 0, RGB.
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for y in 0..h as i32 {
        raw.push(0u8);
        for x in 0..w as i32 {
            let c = fb.get_pixel(x, y);
            raw.extend_from_slice(&[c.r, c.g, c.b]);
        }
    }
    // zlib stream of stored DEFLATE blocks.
    let mut zlib = vec![0x78u8, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(block) = chunks.next() {
        let last = chunks.peek().is_none();
        zlib.push(if last { 1 } else { 0 });
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

fn paint_scene(p: &mut Painter, theme: &Theme) {
    p.clear(theme.background.with_alpha(255));
    if theme.is_glass() {
        p.linear_gradient(
            Rect::new(0.0, 0.0, 720.0, 480.0),
            0.0,
            std::f32::consts::FRAC_PI_4,
            &[
                GradientStop::new(0.0, Color::rgb(18, 34, 56)),
                GradientStop::new(1.0, Color::rgb(64, 32, 72)),
            ],
        );
        p.glass_panel(
            Rect::new(24.0, 24.0, 672.0, 432.0),
            16.0,
            theme.surface,
            12.0,
        );
    } else {
        p.rounded_rect(Rect::new(24.0, 24.0, 672.0, 432.0), 16.0, theme.surface);
        p.border(Rect::new(24.0, 24.0, 672.0, 432.0), 16.0, 1.0, theme.border);
    }
    ProgressBar::determinate(0.62).paint(p, theme, Rect::new(56.0, 64.0, 420.0, 8.0));
    let mut ind = ProgressBar::indeterminate();
    ind.tick(0.45, false);
    ind.paint(p, theme, Rect::new(56.0, 92.0, 420.0, 8.0));
    ProgressRing::new(0.75).paint(p, theme, Point::new(110.0, 180.0), 42.0);
    let mut spinner = Spinner::new();
    spinner.tick(0.35, false);
    spinner.paint(p, theme, Point::new(220.0, 180.0), 30.0);
    ToggleSwitch::new(true).paint(p, theme, Rect::new(300.0, 158.0, 52.0, 30.0));
    ToggleSwitch::new(false).paint(p, theme, Rect::new(376.0, 158.0, 52.0, 30.0));
    SegmentedControl::new(3, 1).paint(p, theme, Rect::new(470.0, 152.0, 196.0, 36.0), Some(2));
    Slider::new(0.0, 100.0, 68.0).paint(p, theme, Rect::new(56.0, 268.0, 420.0, 28.0), 5);
    let mut sb = Scrollbar::new(1200.0, 300.0, true);
    sb.set_offset(420.0);
    sb.paint(p, theme, Rect::new(676.0, 40.0, 12.0, 400.0), true, false);
    // Painter primitives row.
    p.dashed_border(
        Rect::new(56.0, 330.0, 150.0, 84.0),
        10.0,
        2.0,
        theme.accent,
        DashPattern::DASHED,
    );
    p.checkerboard(
        Rect::new(230.0, 330.0, 110.0, 84.0),
        11.0,
        Color::WHITE,
        Color::rgb(190, 190, 190),
    );
    p.linear_gradient(
        Rect::new(364.0, 330.0, 140.0, 84.0),
        12.0,
        std::f32::consts::FRAC_PI_4,
        &[
            GradientStop::new(0.0, theme.accent),
            GradientStop::new(0.55, Color::rgb(168, 85, 247)),
            GradientStop::new(1.0, Color::rgb(249, 115, 22)),
        ],
    );
    p.focus_ring(
        Rect::new(536.0, 342.0, 110.0, 60.0),
        10.0,
        2.0,
        theme.surface.with_alpha(255),
        theme.accent,
    );
    p.ellipse(Point::new(591.0, 372.0), 34.0, 16.0, theme.accent);
}

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    for (name, theme) in [
        ("controls-light.png", Theme::light()),
        ("controls-dark.png", Theme::dark()),
        ("controls-glass.png", Theme::glass()),
    ] {
        let mut fb = Framebuffer::new(720, 480);
        {
            let mut p = Painter::new(&mut fb);
            paint_scene(&mut p, &theme);
        }
        let path = out_dir.join(name);
        std::fs::write(&path, encode_png(&fb)).expect("write png");
        println!("wrote {}", path.display());
    }
}
