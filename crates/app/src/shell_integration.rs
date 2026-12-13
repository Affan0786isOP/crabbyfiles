//! Command-line entry points used by shell integration, plus
//! applying launch paths to the app.
//!
//! The desktop shell invokes us as:
//! - `unify-explorer <folder>` — folder double-click / Open With
//! - `unify-explorer --select <file>` — "Show in Unify Explorer"
//!   context menus (opens the parent, selects the file)
//! - `unify-explorer --new-window` — launcher desktop action
//! - several paths at once — one tab per folder
//!
//! Registration can also be managed headlessly:
//! `--register-shell` (context menus + default file manager),
//! `--set-default`, `--unregister-shell`, `--shell-status`.
//! See `docs/SHELL_INTEGRATION.md`.

use crate::*;
use platform::shell::{self, ShellOptions};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Launch {
    pub paths: Vec<PathBuf>,
    pub select: Option<PathBuf>,
    pub new_window: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Cli {
    Run(Launch),
    /// Print `text` to stdout and exit with `code`.
    Exit {
        code: i32,
        text: String,
    },
}

pub(crate) const USAGE: &str = "\
Unify Explorer — one file explorer for Windows and Linux.

Usage:
  unify-explorer [options] [path ...]

Options:
  --select <path>     Open the parent folder with <path> selected
  --new-window        Open a new window (launcher action)
  --register-shell    Register context menus + default file manager
  --set-default       Register as the default file manager only
  --unregister-shell  Remove all shell registration
  --shell-status      Print current shell registration
  --version           Print version
  --help              This text

Paths that are folders open as tabs; files open their parent
folder with the file selected.
";

fn status_text(status: &shell::ShellStatus) -> String {
    let yn = |b: bool| if b { "yes" } else { "no" };
    format!(
        "Default file manager: {}\nContext menus: {}\n\
         Thumbnail/preview handlers: {}\n{}\n",
        yn(status.default_file_manager),
        yn(status.context_menus),
        yn(status.thumbnail_preview_handlers),
        status.detail
    )
}

fn apply_cli(options: ShellOptions) -> Cli {
    match shell::apply(options) {
        Ok(status) => Cli::Exit {
            code: 0,
            text: status_text(&status),
        },
        Err(err) => Cli::Exit {
            code: 1,
            text: format!("Shell registration failed: {err}\n"),
        },
    }
}

/// Parse argv (without the program name). Pure except for the
/// registration commands, which act immediately.
pub(crate) fn parse_cli<I: Iterator<Item = String>>(args: I) -> Cli {
    let mut launch = Launch::default();
    let mut args = args.peekable();
    let mut only_paths = false;
    while let Some(arg) = args.next() {
        if only_paths {
            launch.paths.push(PathBuf::from(arg));
            continue;
        }
        match arg.as_str() {
            "--" => only_paths = true,
            "--help" | "-h" => {
                return Cli::Exit {
                    code: 0,
                    text: USAGE.to_string(),
                }
            }
            "--version" | "-V" => {
                return Cli::Exit {
                    code: 0,
                    text: format!("unify-explorer {}\n", env!("CARGO_PKG_VERSION")),
                }
            }
            "--new-window" => launch.new_window = true,
            "--select" => match args.next() {
                Some(path) => launch.select = Some(PathBuf::from(path)),
                None => {
                    return Cli::Exit {
                        code: 2,
                        text: "--select needs a path\n".into(),
                    }
                }
            },
            "--register-shell" => {
                return apply_cli(ShellOptions {
                    default_file_manager: true,
                    context_menus: true,
                    thumbnail_preview_handlers: cfg!(windows),
                })
            }
            "--set-default" => {
                let current = shell::current_status();
                return apply_cli(ShellOptions {
                    default_file_manager: true,
                    context_menus: current.context_menus,
                    thumbnail_preview_handlers: current.thumbnail_preview_handlers,
                });
            }
            "--unregister-shell" => return apply_cli(ShellOptions::default()),
            "--shell-status" => {
                return Cli::Exit {
                    code: 0,
                    text: status_text(&shell::current_status()),
                }
            }
            other if other.starts_with("--select=") => {
                launch.select = Some(PathBuf::from(&other["--select=".len()..]));
            }
            other if other.starts_with('-') && other.len() > 1 => {
                return Cli::Exit {
                    code: 2,
                    text: format!("Unknown option: {other}\n\n{USAGE}"),
                }
            }
            path => launch.paths.push(PathBuf::from(path)),
        }
    }
    Cli::Run(launch)
}

/// Handle argv at startup. Returns the launch request, or exits
/// the process for `--help` / registration commands.
pub(crate) fn handle_cli() -> Launch {
    match parse_cli(std::env::args().skip(1)) {
        Cli::Run(launch) => launch,
        Cli::Exit { code, text } => {
            print!("{text}");
            std::process::exit(code);
        }
    }
}

impl App {
    /// Open the folders/files the shell asked for. First folder
    /// reuses the initial tab; further folders get their own tabs.
    pub(crate) fn open_launch(&mut self, launch: &Launch) {
        let mut first = true;
        let mut missing: Vec<String> = Vec::new();
        let mut targets: Vec<(PathBuf, Option<PathBuf>)> =
            launch.paths.iter().map(|p| (p.clone(), None)).collect();
        if let Some(select) = &launch.select {
            targets.push((select.clone(), Some(select.clone())));
        }
        for (path, select) in targets {
            // Relative paths are relative to the shell's cwd.
            let path = if path.is_absolute() {
                path
            } else {
                std::env::current_dir()
                    .unwrap_or_else(|_| PathBuf::from("."))
                    .join(path)
            };
            let select = select.map(|s| {
                if s.is_absolute() {
                    s
                } else {
                    std::env::current_dir()
                        .unwrap_or_else(|_| PathBuf::from("."))
                        .join(s)
                }
            });
            if path.is_dir() && select.is_none() {
                if first {
                    self.navigate(path);
                } else {
                    let id = self.tabs.open("Tab");
                    self.states.insert(id, TabState::new(path));
                    self.reload();
                    self.sync_address();
                }
                first = false;
            } else if path.exists() || select.is_some() {
                // File (or --select target): parent folder + selection.
                let file = select.unwrap_or_else(|| path.clone());
                let parent = if path.is_dir() {
                    path.clone()
                } else {
                    path.parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_else(|| PathBuf::from("/"))
                };
                if first {
                    self.navigate(parent);
                } else {
                    let id = self.tabs.open("Tab");
                    self.states.insert(id, TabState::new(parent));
                    self.reload();
                    self.sync_address();
                }
                first = false;
                if file != self.tab_ref().current {
                    // Hidden files must be visible to be selected.
                    if file
                        .file_name()
                        .map(|n| n.to_string_lossy().starts_with('.'))
                        .unwrap_or(false)
                        && !self.show_hidden
                    {
                        self.set_show_hidden(true);
                    }
                    self.tab().selected = HashSet::from([file]);
                    self.refilter();
                }
            } else {
                missing.push(path.display().to_string());
            }
        }
        if !missing.is_empty() {
            self.tab().status = format!("Not found: {}", missing.join(", "));
        }
    }

    /// Windows: sidebar places from known folders (honors
    /// redirection/OneDrive) instead of guessing under the
    /// profile. No-op elsewhere. Not runtime-tested yet.
    pub(crate) fn refresh_places_from_known_folders(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        {
            use platform::shell::KnownFolder;
            let mut places = Vec::new();
            for (label, folder, icon) in [
                ("Home", KnownFolder::Profile, "home"),
                ("Desktop", KnownFolder::Desktop, "desktop"),
                ("Documents", KnownFolder::Documents, "documents"),
                ("Downloads", KnownFolder::Downloads, "downloads"),
                ("Pictures", KnownFolder::Pictures, "pictures"),
                ("Music", KnownFolder::Music, "music"),
                ("Videos", KnownFolder::Videos, "videos"),
            ] {
                if let Some(path) = shell::known_folder(folder) {
                    if path.is_dir() {
                        places.push(Place {
                            label: label.into(),
                            path,
                            icon,
                        });
                    }
                }
            }
            if !places.is_empty() {
                // Keep the drive entry places() added.
                let drives: Vec<Place> = self
                    .places
                    .iter()
                    .filter(|p| p.icon == "drive")
                    .cloned()
                    .collect();
                places.extend(drives);
                self.places = places;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        parse_cli(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn cli_paths_and_select() {
        assert_eq!(
            parse(&["/home/a", "/home/b"]),
            Cli::Run(Launch {
                paths: vec![PathBuf::from("/home/a"), PathBuf::from("/home/b")],
                select: None,
                new_window: false,
            })
        );
        assert_eq!(
            parse(&["--select", "/home/a/file.txt"]),
            Cli::Run(Launch {
                paths: vec![],
                select: Some(PathBuf::from("/home/a/file.txt")),
                new_window: false,
            })
        );
        assert_eq!(
            parse(&["--select=/x/y", "--new-window", "--", "--weird-name"]),
            Cli::Run(Launch {
                paths: vec![PathBuf::from("--weird-name")],
                select: Some(PathBuf::from("/x/y")),
                new_window: true,
            })
        );
        assert_eq!(parse(&[]), Cli::Run(Launch::default()));
    }

    #[test]
    fn cli_help_version_and_errors() {
        match parse(&["--help"]) {
            Cli::Exit { code: 0, text } => assert!(text.contains("--register-shell")),
            other => panic!("expected help exit, got {other:?}"),
        }
        match parse(&["--version"]) {
            Cli::Exit { code: 0, text } => assert!(text.starts_with("unify-explorer ")),
            other => panic!("expected version exit, got {other:?}"),
        }
        match parse(&["--frobnicate"]) {
            Cli::Exit { code: 2, .. } => {}
            other => panic!("expected error exit, got {other:?}"),
        }
        match parse(&["--select"]) {
            Cli::Exit { code: 2, .. } => {}
            other => panic!("expected error exit, got {other:?}"),
        }
    }
}
