//! Crabby Office — Writer, Sheets and Slides in one native
//! window on the Crabby UI engine (own platform/render/text
//! crates, no frameworks, no new dependencies, no emojis).
//!
//!   crabby-office [--app writer|sheets|slides]
//!                 [--theme light|dark|glass] [--demo]
//!                 [--open file.docx|.xlsx|.pptx|.odt|.ods|.odp]
//!                 [file.docx|...]  (positional, as .desktop %F passes)
//!   crabby-office --app sheets --render out.png  (headless)
//! Env equivalents: CRABBY_OFFICE_APP / _THEME / _RENDER / _OPEN.
//! `--open` imports an Office file read-only (see
//! `crabby_office::import`); saving writes Crabby formats and
//! Export (Ctrl+E) writes .docx+.odt / .xlsx+.ods /
//! .pptx+.odp+outline.
//!
//! Keyboard: typing edits the current surface, Enter commits /
//! new paragraph / next slide, arrows move selection,
//! Ctrl+O opens the in-window path prompt (read-only import),
//! Ctrl+N new (asks before discarding unsaved edits), Ctrl+F
//! Find in Writer, Ctrl+H replace-all in Writer, F5 presenter view in Slides, Ctrl+B/I/U bold/italic/underline,
//! Ctrl+Z undo, Ctrl+Y / Ctrl+Shift+Z redo, Ctrl+E exports,
//! Sheets Ctrl+C/Ctrl+V copy/paste the selection (internal
//! clipboard, relative refs shift) and Ctrl+D/Ctrl+R fill
//! down/right,
//! Ctrl+S saves the
//! Crabby format file for the current surface into the working
//! directory, Delete clears a cell / deletes a shape, Home/End
//! jump to the ends, Tab/Shift+Tab move keyboard focus through
//! controls (Enter/Space activate the focused control),
//! Ctrl+Tab cycles Writer -> Sheets -> Slides, Esc cancels/
//! dismisses (presenter view and keyboard focus included).

use std::path::PathBuf;
use std::time::Duration;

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
    /// Extra positional files beyond the first (desktop %F can
    /// pass several); only the first is opened, the rest are
    /// named in the status line rather than silently dropped.
    extra_files: Vec<String>,
    /// `--open-prompt [initial]`: start with the in-window Open
    /// prompt up (screenshot QA / keyboard-first launch).
    open_prompt: Option<String>,
    /// `--find-prompt[=<initial>]`: start with Writer Find up
    /// (screenshot QA / keyboard-first launch).
    find_prompt: Option<String>,
    render: Option<String>,
    help: bool,
    version: bool,
}

fn parse_args() -> Result<Args, String> {
    parse_argv(std::env::args().skip(1).collect())
}

fn parse_argv(argv: Vec<String>) -> Result<Args, String> {
    let mut a = Args {
        app: None,
        theme: None,
        demo: false,
        open: None,
        extra_files: Vec::new(),
        open_prompt: None,
        find_prompt: None,
        render: None,
        help: false,
        version: false,
    };
    let mut it = argv.into_iter().peekable();
    while let Some(arg) = it.next() {
        // Accept --flag=value as well as --flag value.
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let value = |flag: &str,
                     inline: Option<String>,
                     it: &mut std::iter::Peekable<std::vec::IntoIter<String>>| {
            inline
                .or_else(|| it.next())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "--help" | "-h" => a.help = true,
            "--version" | "-V" => a.version = true,
            "--demo" => a.demo = true,
            "--app" => {
                let v = value("--app", inline, &mut it)?;
                a.app = Some(AppMode::from_str(&v).ok_or_else(|| format!("unknown app {v:?}"))?);
            }
            "--theme" => {
                let v = value("--theme", inline, &mut it)?;
                a.theme =
                    Some(chrome::theme_from_str(&v).ok_or_else(|| format!("unknown theme {v:?}"))?);
            }
            "--open" => a.open = Some(value("--open", inline, &mut it)?),
            "--render" => a.render = Some(value("--render", inline, &mut it)?),
            "--open-prompt" => {
                a.open_prompt = Some(inline.unwrap_or_default());
            }
            "--find-prompt" => {
                a.find_prompt = Some(inline.unwrap_or_default());
            }
            other if !other.starts_with('-') => {
                // Positional file: how .desktop %F / file-manager
                // "Open with" launches us.
                if a.open.is_none() {
                    a.open = Some(other.to_string());
                } else {
                    a.extra_files.push(other.to_string());
                }
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

const HELP: &str = "\
Crabby Office — Writer, Sheets and Slides

Usage: crabby-office [--app writer|sheets|slides]
                     [--theme light|dark|glass] [--demo]
                     [--open <file>] [--render out.png] [file]

  --app <name>    Start on writer|sheets|slides (default writer;
                  env CRABBY_OFFICE_APP works too)
  --theme <name>  Light, Dark or Glass (default light;
                  env CRABBY_OFFICE_THEME too)
  --demo          Seeded demo documents, labelled DEMO DATA
  --open <file>   Import a .docx/.xlsx/.pptx/.odt/.ods/.odp file
                  read-only into its surface (env
                  CRABBY_OFFICE_OPEN too; a positional file
                  argument works the same, as .desktop %F
                  passes). Unsupported features are listed in
                  the status line and a failed import shows an
                  in-window error. Saving still writes the
                  Crabby format file. Ctrl+O opens in-window.
  --open-prompt[=<initial>]
                  Start with the in-window Open prompt up,
                  optionally prefilled (screenshot QA)
  --render <path> Render one frame headlessly to a PNG and exit
                  (demo state; env CRABBY_OFFICE_RENDER too)
  --help          This text
  --version       Print version and exit

Keyboard: typing edits, Enter commits, arrows move selection,
Ctrl+O open, Ctrl+N new (unsaved edits ask first), Ctrl+F find, Ctrl+H replace-all (Writer), F5 presenter view (Slides, Esc exits), Ctrl+B/I/U formatting, Ctrl+Z/Y undo/redo, Ctrl+S
saves the Crabby format file, Ctrl+E exports .docx+.odt (Writer) /
.xlsx+.ods (Sheets, all tabs) / .pptx+.odp+outline (Slides), Delete
clears/deletes, Home/End jump, Tab/Shift+Tab move keyboard focus
(Enter/Space activate), Ctrl+Tab cycles the three apps.
Honest limits: Office import is read-only and partial, and
.docx/.odt/.xlsx/.ods/.pptx/.odp export covers only the Crabby models — see
crates/crabby-office/GAPS.md.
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
    if args.version {
        println!("crabby-office {}", env!("CARGO_PKG_VERSION"));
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
        // A failed import is an in-window error state over an
        // untouched document, not a silent exit: the user who
        // double-clicked the file sees why it did not open.
        if !app.open_path(std::path::Path::new(path)) {
            if let Some(err) = &app.open_error {
                eprintln!("crabby-office: cannot open {err}");
            }
        } else if !args.extra_files.is_empty() {
            app.status = format!(
                "{} ({} more file(s) passed but not opened: {})",
                app.status,
                args.extra_files.len(),
                args.extra_files.join(", ")
            );
        }
    }
    // Screenshot QA: CRABBY_OFFICE_RIBBON=0..4 selects a ribbon
    // tab; Sheets demo render shows two worksheet tabs.
    if let Ok(v) = std::env::var("CRABBY_OFFICE_RIBBON") {
        if let Ok(i) = v.parse::<usize>() {
            app.ribbon_tab = i.min(4);
        }
    }
    if render.is_some() && demo && app.mode == crabby_office::ui::AppMode::Sheets {
        app.add_sheet();
        app.switch_sheet(0);
        app.status =
            "Demo workbook: two sheets on the bottom tabs; Save writes all sheets (.crabworkbook), Export writes .xlsx and .ods."
                .into();
    }
    if let Some(initial) = &args.open_prompt {
        app.begin_open();
        app.open_prompt = Some(initial.clone());
    }
    if let Some(initial) = &args.find_prompt {
        app.mode = AppMode::Writer;
        app.begin_find();
        app.find_prompt = Some(initial.clone());
        if !initial.is_empty() {
            app.confirm_find();
        }
    }
    // Screenshot QA: CRABBY_OFFICE_QA=unsaved shows the
    // unsaved-changes confirmation over an edited demo document.
    if std::env::var("CRABBY_OFFICE_QA").as_deref() == Ok("sheet2") {
        // Screenshot QA: second worksheet tab active.
        app.switch_sheet(1);
    }
    if std::env::var("CRABBY_OFFICE_QA").as_deref() == Ok("merge") {
        // Screenshot QA: a merged title row plus a Shift-selected
        // range ready to merge, on the demo sheet.
        app.mode = AppMode::Sheets;
        app.sheet.set(
            crabby_office::sheet::CellAddr::new(0, 9),
            "Merged title across A10:E10",
        );
        app.sheet.merge_cells(
            crabby_office::sheet::CellAddr::new(0, 9),
            crabby_office::sheet::CellAddr::new(4, 9),
        );
        app.sheet.selected = crabby_office::sheet::CellAddr::new(0, 11);
        app.extend_selection_to(crabby_office::sheet::CellAddr::new(3, 12));
    }
    if std::env::var("CRABBY_OFFICE_QA").as_deref() == Ok("copyfill") {
        // Screenshot QA: a formula column filled down, then the
        // block copied and pasted beside it (relative refs
        // shifted with the block), pasted range still selected.
        app.mode = AppMode::Sheets;
        let at = crabby_office::sheet::CellAddr::new;
        app.sheet.set(at(0, 9), "Fill + copy demo");
        app.sheet.set(at(0, 10), "2");
        app.sheet.set(at(0, 11), "3");
        app.sheet.set(at(0, 12), "4");
        app.sheet.set(at(1, 10), "=A11*10");
        app.sheet.selected = at(1, 10);
        app.extend_selection_to(at(1, 12));
        app.fill_selection(true);
        app.sheet_anchor = None;
        app.sheet.selected = at(0, 10);
        app.extend_selection_to(at(1, 12));
        app.copy_selection();
        app.sheet_anchor = None;
        app.sheet.selected = at(3, 10);
        app.paste_selection();
    }
    if std::env::var("CRABBY_OFFICE_QA").as_deref() == Ok("ifs") {
        // Screenshot QA: multi-criteria IFS aggregates over the
        // demo budget, SUMIFS selected so the formula bar shows
        // the value-range-first argument order.
        app.mode = AppMode::Sheets;
        let at = crabby_office::sheet::CellAddr::new;
        app.sheet.set(at(0, 9), "Lines qty>=10, price>=95");
        app.sheet
            .set(at(1, 9), "=COUNTIFS(B2:B7,\">=10\",C2:C7,\">=95\")");
        app.sheet.set(at(0, 10), "SUMIFS those lines");
        app.sheet
            .set(at(1, 10), "=SUMIFS(D2:D7,B2:B7,\">=10\",C2:C7,\">=95\")");
        app.sheet.set(at(0, 11), "MAXIFS S* lines");
        app.sheet.set(at(1, 11), "=MAXIFS(D2:D7,A2:A7,\"S*\")");
        app.sheet.set(at(0, 12), "MINIFS qty<10");
        app.sheet.set(at(1, 12), "=MINIFS(D2:D7,B2:B7,\"<10\")");
        app.sheet.selected = at(1, 10);
        app.status =
            "COUNTIFS/SUMIFS/AVERAGEIFS/MAXIFS/MINIFS: every criteria pair must match.".into();
    }
    if std::env::var("CRABBY_OFFICE_QA").as_deref() == Ok("replace") {
        app.mode = AppMode::Writer;
        app.begin_replace();
        app.type_text("Harbor");
        app.enter();
        app.type_text("Harbour");
    }
    if std::env::var("CRABBY_OFFICE_QA").as_deref() == Ok("present") {
        app.mode = AppMode::Slides;
        app.set_presenting(true, false);
        app.present_step(true);
    }
    if std::env::var("CRABBY_OFFICE_QA").as_deref() == Ok("unsaved") {
        app.type_text(" (edited)");
        app.activate("act:new");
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
    let mut shown_title = String::new();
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
                modifiers,
            }) => {
                if modifiers.shift {
                    app.click_extend(Point::new(x as f32, y as f32));
                } else {
                    app.click(Point::new(x as f32, y as f32));
                }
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
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'o') => {
                        app.activate("act:open")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'n') => {
                        app.activate("act:new")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'f') => {
                        app.activate("act:find")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'h') => {
                        app.activate("act:replace")
                    }
                    PKey::F(5) => app.activate("act:present"),
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'b') => {
                        app.activate("act:bold")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'i') => {
                        app.activate("act:italic")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'u') => {
                        app.activate("act:underline")
                    }
                    PKey::Escape => {
                        if app.kb_focus && !app.presenting {
                            app.clear_kb_focus();
                        } else {
                            app.escape();
                        }
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'z') && modifiers.shift => {
                        app.activate("act:redo")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'z') => {
                        app.activate("act:undo")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'y') => {
                        app.activate("act:redo")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'c') => {
                        app.activate("act:copy-cells")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'v') => {
                        app.activate("act:paste-cells")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'d') => {
                        app.activate("act:fill-down")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'r') => {
                        app.activate("act:fill-right")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'s') => app.save_to_disk(),
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'e') => {
                        app.export_to_disk()
                    }
                    PKey::PageDown if primary => app.activate("act:sheet-next"),
                    PKey::PageUp if primary => app.activate("act:sheet-prev"),
                    PKey::Enter => {
                        if !app.a11y_activate_focused() {
                            app.enter();
                        }
                    }
                    PKey::Space if app.kb_focus => {
                        app.a11y_activate_focused();
                    }
                    PKey::Backspace => app.backspace(),
                    PKey::Delete => app.delete_key(),
                    PKey::Home => app.home_end(false),
                    PKey::End => app.home_end(true),
                    PKey::PageDown => app.move_selection(0, 1),
                    PKey::PageUp => app.move_selection(0, -1),
                    PKey::Tab if primary => {
                        app.mode = match app.mode {
                            AppMode::Writer => AppMode::Sheets,
                            AppMode::Sheets => AppMode::Slides,
                            AppMode::Slides => AppMode::Writer,
                        };
                        app.presenting = false;
                        app.status =
                            format!("{} — Ctrl+Tab cycles the three apps.", app.mode.name());
                    }
                    PKey::Tab => {
                        app.a11y_tab(modifiers.shift);
                    }
                    PKey::Left if modifiers.shift => app.extend_selection(-1, 0),
                    PKey::Left => app.move_selection(-1, 0),
                    PKey::Right if modifiers.shift => app.extend_selection(1, 0),
                    PKey::Right => app.move_selection(1, 0),
                    PKey::Up if modifiers.shift => app.extend_selection(0, -1),
                    PKey::Up => app.move_selection(0, -1),
                    PKey::Down if modifiers.shift => app.extend_selection(0, 1),
                    PKey::Down => app.move_selection(0, 1),
                    _ => {}
                }
                dirty = true;
            }
            _ => {}
        }
        if app.poll_a11y_commands() {
            dirty = true;
        }
        if dirty {
            let title = app.title();
            if title != shown_title {
                window.set_title(&title);
                shown_title = title;
            }
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&mut app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
            dirty = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn positional_file_is_open_target() {
        // How packaging/linux/suite/crabby-office.desktop (%F)
        // and file-manager "Open with" launch the app.
        let a = parse_argv(argv(&["/home/user/report.docx"])).unwrap();
        assert_eq!(a.open.as_deref(), Some("/home/user/report.docx"));
        assert!(a.extra_files.is_empty());
        let a = parse_argv(argv(&["one.odt", "two.docx"])).unwrap();
        assert_eq!(a.open.as_deref(), Some("one.odt"));
        assert_eq!(a.extra_files, ["two.docx"]);
    }

    #[test]
    fn flag_equals_and_unknown_flag() {
        let a = parse_argv(argv(&["--open=book.xlsx", "--theme=dark"])).unwrap();
        assert_eq!(a.open.as_deref(), Some("book.xlsx"));
        assert_eq!(a.theme, Some(ThemeKind::Dark));
        assert!(parse_argv(argv(&["--bogus"])).is_err());
        assert!(parse_argv(argv(&["--open"])).is_err());
    }

    #[test]
    fn version_flag() {
        assert!(parse_argv(argv(&["--version"])).unwrap().version);
        assert!(parse_argv(argv(&["-V"])).unwrap().version);
        assert!(!parse_argv(argv(&[])).unwrap().version);
    }
}
