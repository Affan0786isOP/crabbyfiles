//! Crabby Office — Writer, Sheets and Slides in one native
//! window on the Crabby UI engine (own platform/render/text
//! crates, no frameworks, no new dependencies, no emojis).
//!
//!   crabby-office [--app writer|sheets|slides]
//!                 [--theme light|dark|glass] [--demo]
//!                 [--open file.docx|.xlsx|.pptx|.odt|.ods|.odp]
//!   crabby-office --app sheets --render out.png  (headless)
//! Env equivalents: CRABBY_OFFICE_APP / _THEME / _RENDER / _OPEN.
//! `--open` imports an Office file read-only (see
//! `crabby_office::import`); saving still writes Crabby formats.
//!
//! Keyboard: typing edits the current surface, Enter commits /
//! new paragraph / next slide, arrows move selection,
//! Ctrl+Z undo, Ctrl+Y redo, Ctrl+S saves the Crabby format
//! file for the current surface into the working directory,
//! Tab cycles Writer -> Sheets -> Slides.

use std::path::PathBuf;
use std::time::Duration;

use crabby_office::import::import_path;
use crabby_office::ui::{draw, AppMode, OfficeApp};
use crabby_suite_ui::chrome::{self, Text};
use foundation::Point;
use platform::{create_window, Event, Key as PKey, MouseButton, WindowConfig};
use render::Framebuffer;
use ui::ThemeKind;

struct Args {
    app: Option<AppMode>,
    theme: Option<ThemeKind>,
    demo: bool,
    open: Option<String>,
    render: Option<String>,
    help: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        app: None,
        theme: None,
        demo: false,
        open: None,
        render: None,
        help: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |flag: &str| it.next().ok_or_else(|| format!("{flag} needs a value"));
        match arg.as_str() {
            "--help" | "-h" => a.help = true,
            "--demo" => a.demo = true,
            "--app" => {
                let v = value("--app")?;
                a.app = Some(AppMode::from_str(&v).ok_or_else(|| format!("unknown app {v:?}"))?);
            }
            "--theme" => {
                let v = value("--theme")?;
                a.theme =
                    Some(chrome::theme_from_str(&v).ok_or_else(|| format!("unknown theme {v:?}"))?);
            }
            "--open" => a.open = Some(value("--open")?),
            "--render" => a.render = Some(value("--render")?),
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

const HELP: &str = "\
Crabby Office — Writer, Sheets and Slides

Usage: crabby-office [--app writer|sheets|slides]
                     [--theme light|dark|glass] [--demo]
                     [--open <file>] [--render out.png]

  --app <name>    Start on writer|sheets|slides (default writer;
                  env CRABBY_OFFICE_APP works too)
  --theme <name>  Light, Dark or Glass (default light;
                  env CRABBY_OFFICE_THEME too)
  --demo          Seeded demo documents, labelled DEMO DATA
  --open <file>   Import a .docx/.xlsx/.pptx/.odt/.ods/.odp file
                  read-only into its surface (env
                  CRABBY_OFFICE_OPEN too); unsupported features
                  are listed in the status line. Saving still
                  writes the Crabby format file.
  --render <path> Render one frame headlessly to a PNG and exit
                  (demo state; env CRABBY_OFFICE_RENDER too)
  --help          This text

Keyboard: typing edits, Enter commits, arrows move selection,
Ctrl+Z/Y undo/redo, Ctrl+S saves the Crabby format file,
Tab cycles the three apps. Honest limits: Office import is
read-only and partial — see crates/crabby-office/GAPS.md.
";

fn main() {
    platform::enable_dpi_awareness();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-office: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{HELP}");
        return;
    }
    let mode = args
        .app
        .or_else(|| {
            std::env::var("CRABBY_OFFICE_APP")
                .ok()
                .and_then(|v| AppMode::from_str(&v))
        })
        .unwrap_or(AppMode::Writer);
    let kind = args
        .theme
        .or_else(|| {
            std::env::var("CRABBY_OFFICE_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let render = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_OFFICE_RENDER").ok());
    let open = args
        .open
        .clone()
        .or_else(|| std::env::var("CRABBY_OFFICE_OPEN").ok());
    // An opened file replaces the demo seed; --render alone
    // still renders demo state for screenshot QA.
    let demo = open.is_none() && (args.demo || render.is_some());
    let mut app = OfficeApp::new(kind, mode, demo);
    if let Some(path) = &open {
        match import_path(std::path::Path::new(path)) {
            Ok(imported) => {
                let name = std::path::Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone());
                app.load_imported(imported, &name);
            }
            Err(e) => {
                eprintln!("crabby-office: cannot open {path}: {e}");
                std::process::exit(1);
            }
        }
    }
    let text = Text::load();

    if let Some(path) = render {
        let (w, h) = (1280u32, 820u32);
        let mut fb = Framebuffer::new(w, h);
        draw(&mut app, &text, &mut fb, w as f32, h as f32, 1.0);
        let png = crabby_suite_ui::encode_png_argb(fb.pixels(), w, h);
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
        title: "Crabby Office".into(),
        width: 1280,
        height: 820,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-office: {e}");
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
                app.hover = Point::new(x as f32, y as f32);
                dirty = true;
            }
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => {
                app.click(Point::new(x as f32, y as f32));
                dirty = true;
            }
            Some(Event::Text(s)) => {
                app.type_text(&s);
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
                        app.activate("act:undo")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'y') => {
                        app.activate("act:redo")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'s') => {
                        let (name, payload) = app.save_payload();
                        match std::fs::write(&name, payload) {
                            Ok(()) => {
                                app.status = format!("Saved {name} in the working directory.")
                            }
                            Err(e) => app.status = format!("Save failed: {e}"),
                        }
                    }
                    PKey::Enter => app.enter(),
                    PKey::Backspace => app.backspace(),
                    PKey::Tab => {
                        app.mode = match app.mode {
                            AppMode::Writer => AppMode::Sheets,
                            AppMode::Sheets => AppMode::Slides,
                            AppMode::Slides => AppMode::Writer,
                        };
                        app.status = format!("{} — Tab cycles the three apps.", app.mode.name());
                    }
                    PKey::Left => app.move_selection(-1, 0),
                    PKey::Right => app.move_selection(1, 0),
                    PKey::Up => app.move_selection(0, -1),
                    PKey::Down => app.move_selection(0, 1),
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
