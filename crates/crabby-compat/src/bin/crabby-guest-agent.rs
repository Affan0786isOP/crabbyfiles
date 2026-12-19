//! `crabby-guest-agent` — the guest-side agent binary for the
//! seamless-VM guest-agent protocol (Leap 8). Runs inside the
//! guest, connects to the host over the virtio-serial device
//! (`/dev/virtio-ports/org.crabbyfiles.guest-agent.0`) or a
//! Unix socket, and serves the session loop in
//! `crabby_compat::guest_agent_daemon`.
//!
//! House style: dry run unless `--execute` — without it the
//! binary prints its plan (target, honestly offered caps,
//! seams) and connects nothing. `--probe` prints the probed
//! guest environment. Caps are offered only for seams that
//! are configured (`--windows-feed`, `--clipboard-file`);
//! heartbeat is always real. See the daemon module docs for
//! the honest capability model.

use crabby_compat::clipboard_bridge::{
    clipboard_apply_plan, read_clipboard_input, validate_clipboard_bytes, write_clipboard_seam,
    ClipboardTool,
};
use crabby_compat::drag_drop::{plan_drop_sync, read_drag_inbox, sync_drop_dir, write_drag_outbox};
use crabby_compat::guest_agent::{caps, MAX_FILE_BYTES};
use crabby_compat::guest_agent_daemon::{
    offered_caps, probe_environment, run_guest_agent, EndReason, GuestAgentConfig,
    DEFAULT_DEVICE_PATH,
};
use crabby_compat::hyprland_window_control::{
    apply_hyprland_window_control, HyprlandWindowControlRequest,
};
use crabby_compat::wayland_clipboard::{read_wayland_clipboard, serve_wayland_clipboard};
use crabby_compat::wayland_enum::enumerate_wayland_windows;
use crabby_compat::wayland_window_control::{
    apply_wayland_window_control, WaylandWindowControlRequest,
};
use crabby_compat::window_feed::{
    format_windows_feed, produce_windows, read_enumerator_input, write_windows_feed, FeedSource,
};
use crabby_compat::x11_clipboard::{read_x11_clipboard, serve_x11_clipboard};
use crabby_compat::x11_enum::enumerate_x11_windows;
use crabby_compat::x11_window_control::{
    apply_x11_window_control, WindowControlAction, MAX_WINDOW_CONTROL_REQUESTS,
};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "\
crabby-guest-agent — guest-side seamless-VM agent (dry run unless --execute)

usage:
  crabby-guest-agent [--socket PATH | --device PATH] [--name NAME]
                     [--windows-feed FILE] [--window-control-file FILE]
                     [--clipboard-file FILE]
                     [--drag-drop-dir DIR]
                     [--file-inbox DIR] [--file-outbox DIR]
                     [--file-max-mib N]
                     [--heartbeat-secs N] [--poll-ms N] [--max-secs N]
                     [--handshake-secs N] [--reconnect-secs N] [--execute]
  crabby-guest-agent --probe
  crabby-guest-agent feed --from wmctrl|sway|hyprland|x11|wayland
                     [--input FILE] [--display DISPLAY]
                     [--out FILE] [--execute]
  crabby-guest-agent clipboard --from xclip|xsel|wl|x11|wayland
                     [--input FILE] [--display DISPLAY]
                     [--out FILE] [--execute]
  crabby-guest-agent clipboard --apply xclip|xsel|wl --seam FILE
  crabby-guest-agent clipboard --apply x11|wayland --seam FILE
                     [--display DISPLAY] [--serve-secs N]
                     [--execute]
  crabby-guest-agent drag-drop --dir DIR --offer NAME [NAME...] [--execute]
  crabby-guest-agent drag-drop --dir DIR --clear [--execute]
  crabby-guest-agent drag-drop --dir DIR --show-inbox
  crabby-guest-agent drag-drop --dir DIR --sync-drop DROP_DIR [--execute]
  crabby-guest-agent window-control --apply x11 [--display DISPLAY]
                     --request focus:ID [--request close:ID ...]
                     [--execute]
  crabby-guest-agent window-control --apply wayland
                     [--display DISPLAY]
                     --request focus:ID --title TITLE
                     [--request close:ID --title TITLE ...]
                     [--execute]
  crabby-guest-agent window-control --apply hyprland
                     [--hyprctl-bin PATH]
                     --request focus:ID --title TITLE
                     [--request close:ID --title TITLE ...]
                     [--execute]
  crabby-guest-agent --help

  --socket PATH        connect to an existing Unix socket (host serve end)
  --device PATH        virtio-serial device (default
                       /dev/virtio-ports/org.crabbyfiles.guest-agent.0)
  --windows-feed FILE  windows seam: id<TAB>title[<TAB>focused] per line;
                       enables the windows cap
  --window-control-file FILE
                       window-control seam: validated host focus/close
                       requests recorded as seq<TAB>focus|close<TAB>id
                       under a #session header for a bridge to act on;
                       enables the window-control cap (needs
                       --windows-feed)
  --clipboard-file F   clipboard seam file synced both ways;
                       enables the clipboard cap
  --drag-drop-dir DIR  drag-drop seam directory (outbox/inbox
                       name lists); enables the drag-drop cap
  --file-inbox DIR     receive host files into this existing
                       directory (never overwriting); enables
                       the file-transfer and file-resume caps
  --file-outbox DIR    offer regular files placed in this
                       directory to the host (renamed .sent
                       once stored); enables the file-transfer
                       and file-resume caps
  --file-max-mib N     per-file size cap in MiB (default 512,
                       the protocol ceiling; needs an inbox
                       and/or outbox)
  --heartbeat-secs N   heartbeat interval (default 5)
  --poll-ms N          seam poll interval (default 250)
  --max-secs N         stop cleanly after N seconds (default: run on)
  --handshake-secs N   wait for host hello-ack (default 30, capped
                       by --max-secs)
  --reconnect-secs N   retry a dropped connection every N seconds
                       (default 0 = off; host shutdown never reconnects)
  --probe              print probed guest environment, connect nothing
  --execute            actually connect and serve the session

feed: turn enumerator output into a --windows-feed file. Pipe
`wmctrl -l`, `swaymsg -t get_tree`, or `hyprctl clients -j`
output on stdin (or --input FILE); dry run prints the feed,
--execute --out FILE writes it atomically (0600). The agent
never spawns the enumerator itself. `--from x11` and
`--from wayland` enumerate the display natively over its
socket instead (--display overrides $DISPLAY /
$WAYLAND_DISPLAY; --input is refused); a compositor without
zwlr_foreign_toplevel_manager_v1 is an honest error.

clipboard: bridge the --clipboard-file seam. Intake pipes a
clipboard reader's output (`xclip -selection clipboard -o`,
`xsel --clipboard --output`, `wl-paste --no-newline`) on
stdin (or --input FILE), or reads the CLIPBOARD selection
natively with --from x11 (TARGETS negotiation, INCR
reassembly; local displays only) or --from wayland
(data-control mime negotiation over the compositor
socket; --display overrides $WAYLAND_DISPLAY); dry run
validates and
reports byte count/format only (contents are never
printed), --execute --out FILE writes the seam atomically
(0600). --apply prints the exact writer command for the
seam's current bytes (format-aware; xsel cannot apply PNG)
and runs nothing; --apply x11|wayland --execute instead
owns the selection itself and answers requests with the
seam bytes for --serve-secs (default 30), ending early if
another client takes the selection. The agent never spawns
a clipboard tool itself.

drag-drop: bridge the --drag-drop-dir seam. --offer records base
names (never paths) as the current guest->host offer in
DIR/outbox; --clear empties it; --show-inbox prints the recorded
host->guest offer names from DIR/inbox; --sync-drop mirrors a
watched drop directory into DIR/outbox (base names of regular
files and directories, sorted; dotfiles and symlinks skipped;
hostile or over-cap listings refused whole; an empty drop
directory clears the offer) and mirrors a non-empty DIR/inbox
into DIR/received.names. Dry run validates and prints the plan
without writing; --execute writes atomically (0600), sync
printing counts only. Names only: nothing is materialized as
files.

window-control: apply host focus/close requests to guest
windows natively. --apply x11 sends EWMH client messages
(_NET_ACTIVE_WINDOW / _NET_CLOSE_WINDOW) to the window
manager over the display socket (local displays only;
--display overrides $DISPLAY). --apply wayland sends
foreign-toplevel activate/close requests over the
compositor socket (--display overrides $WAYLAND_DISPLAY);
handle ids are connection-local, so each --request must be
immediately followed by --title TITLE and is matched by
exact title only — zero or duplicate title matches are
refused, never guessed. --apply hyprland runs
`hyprctl clients -j` (--hyprctl-bin PATH overrides the
binary, default `hyprctl` on $PATH) and dispatches
focuswindow/closewindow by client address; feed ids are
folded addresses that cannot be dispatched on, so each
--request likewise needs its --title TITLE and is matched
by exact title only, hidden/unmapped clients excluded.
Dry run prints the plan (title length only) and connects
and spawns nothing; --execute sends/dispatches, printing
counts only. Only ids the WM lists in _NET_CLIENT_LIST
are acted on for x11 — unknown ids are refused, never
guessed — and the WM/compositor may still ignore a
request; the host confirms via window announcements.

Without seams only the heartbeat cap is offered: this build has
no display protocol, and the agent never invents windows,
clipboard contents, or drag offers. File transfer is likewise
opt-in: the file-transfer and file-resume caps are offered
only with --file-inbox and/or --file-outbox configured. Window
control is likewise opt-in: the window-control cap is offered
only with both --windows-feed and --window-control-file, and the
serving agent records requests for a bridge rather than acting
on them; applying them natively is the separate window-control
subcommand above, run explicitly with --execute.";

struct Args {
    socket: Option<PathBuf>,
    device: Option<PathBuf>,
    config: GuestAgentConfig,
    reconnect: Duration,
    probe: bool,
    execute: bool,
}

fn utf8_args<I: Iterator<Item = std::ffi::OsString>>(args: I) -> Result<Vec<String>, String> {
    args.map(|a| {
        a.into_string()
            .map_err(|_| "argument is not valid UTF-8".to_string())
    })
    .collect()
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut out = Args {
        socket: None,
        device: None,
        config: GuestAgentConfig::default(),
        reconnect: Duration::ZERO,
        probe: false,
        execute: false,
    };
    let mut seen: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let value = |i: &mut usize| -> Result<String, String> {
            *i += 1;
            args.get(*i)
                .cloned()
                .ok_or_else(|| format!("{arg} needs a value"))
        };
        match arg {
            "--socket"
            | "--device"
            | "--name"
            | "--windows-feed"
            | "--window-control-file"
            | "--clipboard-file"
            | "--drag-drop-dir"
            | "--file-inbox"
            | "--file-outbox"
            | "--file-max-mib"
            | "--heartbeat-secs"
            | "--poll-ms"
            | "--max-secs"
            | "--handshake-secs"
            | "--reconnect-secs" => {
                if seen.contains(&arg) {
                    return Err(format!("{arg} given twice"));
                }
                seen.push(match arg {
                    "--socket" => "--socket",
                    "--device" => "--device",
                    "--name" => "--name",
                    "--windows-feed" => "--windows-feed",
                    "--window-control-file" => "--window-control-file",
                    "--clipboard-file" => "--clipboard-file",
                    "--drag-drop-dir" => "--drag-drop-dir",
                    "--file-inbox" => "--file-inbox",
                    "--file-outbox" => "--file-outbox",
                    "--file-max-mib" => "--file-max-mib",
                    "--heartbeat-secs" => "--heartbeat-secs",
                    "--poll-ms" => "--poll-ms",
                    "--max-secs" => "--max-secs",
                    "--handshake-secs" => "--handshake-secs",
                    _ => "--reconnect-secs",
                });
                let v = value(&mut i)?;
                match arg {
                    "--socket" => out.socket = Some(PathBuf::from(v)),
                    "--device" => out.device = Some(PathBuf::from(v)),
                    "--name" => out.config.agent_name = v,
                    "--windows-feed" => out.config.windows_feed = Some(PathBuf::from(v)),
                    "--window-control-file" => {
                        out.config.window_control_file = Some(PathBuf::from(v))
                    }
                    "--clipboard-file" => out.config.clipboard_file = Some(PathBuf::from(v)),
                    "--drag-drop-dir" => out.config.drag_drop_dir = Some(PathBuf::from(v)),
                    "--file-inbox" => out.config.file_inbox_dir = Some(PathBuf::from(v)),
                    "--file-outbox" => out.config.file_outbox_dir = Some(PathBuf::from(v)),
                    "--file-max-mib" => {
                        let mib = parse_positive(&v, arg)?;
                        if mib > MAX_FILE_BYTES / (1024 * 1024) {
                            return Err(format!(
                                "{arg} is over the {} MiB protocol ceiling, got {mib}",
                                MAX_FILE_BYTES / (1024 * 1024)
                            ));
                        }
                        out.config.file_max_bytes = mib * 1024 * 1024;
                    }
                    "--heartbeat-secs" => {
                        out.config.heartbeat_interval =
                            Duration::from_secs(parse_positive(&v, arg)?)
                    }
                    "--poll-ms" => {
                        out.config.poll_interval = Duration::from_millis(parse_positive(&v, arg)?)
                    }
                    "--max-secs" => {
                        out.config.max_runtime = Some(Duration::from_secs(parse_positive(&v, arg)?))
                    }
                    "--handshake-secs" => {
                        out.config.handshake_timeout = Duration::from_secs(parse_positive(&v, arg)?)
                    }
                    _ => out.reconnect = Duration::from_secs(parse_positive(&v, arg)?),
                }
            }
            "--probe" | "--execute" => {
                if seen.contains(&arg) {
                    return Err(format!("{arg} given twice"));
                }
                seen.push(if arg == "--probe" {
                    "--probe"
                } else {
                    "--execute"
                });
                if arg == "--probe" {
                    out.probe = true;
                } else {
                    out.execute = true;
                }
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
        i += 1;
    }
    if out.config.window_control_file.is_some() && out.config.windows_feed.is_none() {
        return Err("--window-control-file needs --windows-feed".into());
    }
    if seen.contains(&"--file-max-mib")
        && out.config.file_inbox_dir.is_none()
        && out.config.file_outbox_dir.is_none()
    {
        return Err("--file-max-mib needs --file-inbox and/or --file-outbox".into());
    }
    if out.config.file_inbox_dir.is_some()
        && out.config.file_inbox_dir == out.config.file_outbox_dir
    {
        return Err("--file-inbox and --file-outbox must be different directories".into());
    }
    if out.socket.is_some() && out.device.is_some() {
        return Err("--socket and --device are mutually exclusive".into());
    }
    if out.probe && out.execute {
        return Err("--probe and --execute are mutually exclusive".into());
    }
    Ok(out)
}

/// Reconnect wait, capped at the `--max-secs` deadline so a
/// long reconnect interval cannot overshoot a bounded run.
fn reconnect_sleep(reconnect: Duration, deadline: Option<Instant>, now: Instant) -> Duration {
    match deadline {
        Some(deadline) => reconnect.min(deadline.saturating_duration_since(now)),
        None => reconnect,
    }
}

fn parse_positive(v: &str, arg: &str) -> Result<u64, String> {
    let n: u64 = v
        .parse()
        .map_err(|_| format!("{arg} needs a positive integer, got {v:?}"))?;
    if n == 0 {
        return Err(format!("{arg} needs a positive integer, got 0"));
    }
    Ok(n)
}

fn caps_label(caps_bits: u32) -> String {
    let mut names = Vec::new();
    if caps_bits & caps::WINDOWS != 0 {
        names.push("windows");
    }
    if caps_bits & caps::CLIPBOARD != 0 {
        names.push("clipboard");
    }
    if caps_bits & caps::DRAG_DROP != 0 {
        names.push("drag-drop");
    }
    if caps_bits & caps::HEARTBEAT != 0 {
        names.push("heartbeat");
    }
    if caps_bits & caps::FILE_TRANSFER != 0 {
        names.push("file-transfer");
    }
    if caps_bits & caps::FILE_RESUME != 0 {
        names.push("file-resume");
    }
    if caps_bits & caps::WINDOW_CONTROL != 0 {
        names.push("window-control");
    }
    if names.is_empty() {
        "none".into()
    } else {
        names.join(",")
    }
}

/// Open the virtio-serial device, proving the opened handle
/// is the character device the pre-open stat approved. The
/// spelled path legitimately is a symlink (`/dev/virtio-ports/*`
/// -> `../vport*`), so links are followed — but the open is
/// `O_NONBLOCK` (a fifo swapped in after the stat refuses
/// instead of blocking the open forever) and the handle is
/// re-stat'ed for type + `(dev, ino)` identity against the
/// pre-open stat (a different character device swapped in
/// refuses). `O_NONBLOCK` is cleared again before the session
/// loop, which expects blocking reads.
#[cfg(unix)]
fn open_device(device: &std::path::Path) -> Result<std::fs::File, String> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
    let metadata = std::fs::metadata(device).map_err(|e| {
        format!(
            "cannot stat {}: {e} (is the virtio-serial guest-agent port present? \
             or pass --socket)",
            device.display()
        )
    })?;
    if !metadata.file_type().is_char_device() {
        return Err(format!(
            "{} is not a character device; refusing to open it as the \
             virtio-serial port",
            device.display()
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const O_NONBLOCK: i32 = 0o4000;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const O_NONBLOCK: i32 = 0x0004;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(O_NONBLOCK)
        .open(device)
        .map_err(|e| format!("cannot open {}: {e}", device.display()))?;
    let opened = file
        .metadata()
        .map_err(|e| format!("cannot stat {}: {e}", device.display()))?;
    if !opened.file_type().is_char_device()
        || (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino())
    {
        return Err(format!(
            "{} changed while opening; refusing to use it as the virtio-serial port",
            device.display()
        ));
    }
    // Clear O_NONBLOCK for the blocking session loop (the
    // crate has no libc dependency; fcntl is declared
    // directly, the same FFI pattern as the Wayland pipe).
    extern "C" {
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }
    const F_GETFL: i32 = 3;
    const F_SETFL: i32 = 4;
    use std::os::unix::io::AsRawFd;
    let raw = file.as_raw_fd();
    // SAFETY: raw is a live descriptor owned by `file`;
    // F_GETFL/F_SETFL take no pointer argument.
    let flags = unsafe { fcntl(raw, F_GETFL) };
    if flags < 0 || unsafe { fcntl(raw, F_SETFL, flags & !O_NONBLOCK) } < 0 {
        return Err(format!(
            "cannot restore blocking mode on {}: {}",
            device.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(file)
}

#[cfg(unix)]
fn connect(
    args: &Args,
) -> Result<(Box<dyn std::io::Read + Send>, Box<dyn std::io::Write>), String> {
    use std::os::unix::fs::FileTypeExt;
    use std::os::unix::net::UnixStream;
    if let Some(socket) = &args.socket {
        // symlink_metadata: a linked socket path would send
        // the session to whatever endpoint the link names
        // (same refusal as QMP/SPICE/guest-agent client).
        let metadata = std::fs::symlink_metadata(socket)
            .map_err(|e| format!("cannot stat {}: {e}", socket.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "{} is a symlink; refusing to connect through it",
                socket.display()
            ));
        }
        if !metadata.file_type().is_socket() {
            return Err(format!(
                "{} exists but is not a socket; refusing to connect",
                socket.display()
            ));
        }
        let stream = UnixStream::connect(socket)
            .map_err(|e| format!("cannot connect to {}: {e}", socket.display()))?;
        let reader = stream
            .try_clone()
            .map_err(|e| format!("cannot clone socket: {e}"))?;
        Ok((Box::new(reader), Box::new(stream)))
    } else {
        let device = args
            .device
            .clone()
            .unwrap_or_else(|| PathBuf::from(DEFAULT_DEVICE_PATH));
        let file = open_device(&device)?;
        let reader = file
            .try_clone()
            .map_err(|e| format!("cannot clone device: {e}"))?;
        Ok((Box::new(reader), Box::new(file)))
    }
}

#[cfg(not(unix))]
fn connect(
    _args: &Args,
) -> Result<(Box<dyn std::io::Read + Send>, Box<dyn std::io::Write>), String> {
    Err("crabby-guest-agent transport is only available on Unix guests".into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedKind {
    /// Operator-piped enumerator output (wmctrl/sway/hyprland).
    Piped(FeedSource),
    /// Native X11/EWMH enumeration over the display socket.
    X11,
    /// Native Wayland enumeration (foreign-toplevel) over
    /// the compositor socket.
    Wayland,
}

impl FeedKind {
    fn describe(self) -> String {
        match self {
            FeedKind::Piped(source) => source.command().to_string(),
            FeedKind::X11 => "native X11/EWMH enumeration".to_string(),
            FeedKind::Wayland => "native Wayland enumeration".to_string(),
        }
    }
}

struct FeedArgs {
    source: FeedKind,
    input: Option<PathBuf>,
    display: Option<String>,
    out: Option<PathBuf>,
    execute: bool,
}

fn parse_feed_args(args: &[String]) -> Result<FeedArgs, String> {
    let mut source: Option<FeedKind> = None;
    let mut input: Option<PathBuf> = None;
    let mut display: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut execute = false;
    let mut seen: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--from" | "--input" | "--display" | "--out" => {
                if seen.contains(&arg) {
                    return Err(format!("{arg} given twice"));
                }
                seen.push(match arg {
                    "--from" => "--from",
                    "--input" => "--input",
                    "--display" => "--display",
                    _ => "--out",
                });
                i += 1;
                let v = args
                    .get(i)
                    .cloned()
                    .ok_or_else(|| format!("{arg} needs a value"))?;
                match arg {
                    "--from" => {
                        source = Some(if v == "x11" {
                            FeedKind::X11
                        } else if v == "wayland" {
                            FeedKind::Wayland
                        } else {
                            FeedKind::Piped(FeedSource::parse(&v).ok_or_else(|| {
                                format!("--from needs wmctrl, sway, hyprland, x11, or wayland, got {v:?}")
                            })?)
                        })
                    }
                    "--input" => input = Some(PathBuf::from(v)),
                    "--display" => display = Some(v),
                    _ => out = Some(PathBuf::from(v)),
                }
            }
            "--execute" => {
                if execute {
                    return Err("--execute given twice".into());
                }
                execute = true;
            }
            other => return Err(format!("unknown feed argument {other:?}")),
        }
        i += 1;
    }
    let source = source.ok_or("feed needs --from wmctrl|sway|hyprland|x11|wayland")?;
    if execute && out.is_none() {
        return Err("feed --execute needs --out FILE".into());
    }
    if matches!(source, FeedKind::X11 | FeedKind::Wayland) && input.is_some() {
        return Err(
            "feed --from x11/wayland enumerates the display itself; --input is refused".into(),
        );
    }
    if !matches!(source, FeedKind::X11 | FeedKind::Wayland) && display.is_some() {
        return Err("feed --display only applies to --from x11/wayland".into());
    }
    Ok(FeedArgs {
        source,
        input,
        display,
        out,
        execute,
    })
}

fn run_feed(args: &[String]) -> ExitCode {
    let feed = match parse_feed_args(args) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("crabby-guest-agent feed: {e}");
            return ExitCode::from(2);
        }
    };
    let windows = match feed.source {
        FeedKind::X11 => {
            let spec = feed
                .display
                .clone()
                .or_else(|| std::env::var("DISPLAY").ok())
                .unwrap_or_else(|| ":0".to_string());
            enumerate_x11_windows(&spec)
        }
        FeedKind::Wayland => enumerate_wayland_windows(feed.display.as_deref()),
        FeedKind::Piped(source) => read_enumerator_input(feed.input.as_deref())
            .and_then(|text| produce_windows(source, &text)),
    };
    let windows = match windows {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-guest-agent feed: {e}");
            return ExitCode::from(1);
        }
    };
    if feed.execute {
        let out = feed.out.as_deref().expect("checked in parse_feed_args");
        match write_windows_feed(out, &windows) {
            Ok(()) => {
                println!(
                    "wrote {} window(s) from {} to {}",
                    windows.len(),
                    feed.source.describe(),
                    out.display()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("crabby-guest-agent feed: {e}");
                ExitCode::from(1)
            }
        }
    } else {
        match format_windows_feed(&windows) {
            Ok(text) => {
                print!("{text}");
                eprintln!(
                    "dry run: {} window(s) from {}; re-run with --execute --out FILE to write the feed",
                    windows.len(),
                    feed.source.describe()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("crabby-guest-agent feed: {e}");
                ExitCode::from(1)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipboardKind {
    /// Operator-piped reader/writer tool (xclip/xsel/wl).
    Tool(ClipboardTool),
    /// Native X11 selection client (no tool spawned).
    X11,
    /// Native Wayland data-control client (no tool spawned).
    Wayland,
}

impl ClipboardKind {
    fn parse(label: &str) -> Option<Self> {
        match label {
            "x11" => Some(Self::X11),
            "wayland" => Some(Self::Wayland),
            _ => ClipboardTool::parse(label).map(Self::Tool),
        }
    }

    /// Native display-protocol clients read/serve the
    /// selection themselves; tools are operator-piped.
    fn native(self) -> bool {
        matches!(self, Self::X11 | Self::Wayland)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Tool(tool) => tool.label(),
            Self::X11 => "x11",
            Self::Wayland => "wayland",
        }
    }
}

enum ClipboardMode {
    Intake {
        kind: ClipboardKind,
        input: Option<PathBuf>,
        display: Option<String>,
        out: Option<PathBuf>,
        execute: bool,
    },
    Apply {
        kind: ClipboardKind,
        seam: PathBuf,
        display: Option<String>,
        serve_secs: u64,
        execute: bool,
    },
}

fn parse_clipboard_args(args: &[String]) -> Result<ClipboardMode, String> {
    let mut from: Option<ClipboardKind> = None;
    let mut apply: Option<ClipboardKind> = None;
    let mut input: Option<PathBuf> = None;
    let mut display: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut seam: Option<PathBuf> = None;
    let mut serve_secs: Option<u64> = None;
    let mut execute = false;
    let mut seen: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--from" | "--apply" | "--input" | "--display" | "--out" | "--seam"
            | "--serve-secs" => {
                if seen.contains(&arg) {
                    return Err(format!("{arg} given twice"));
                }
                seen.push(match arg {
                    "--from" => "--from",
                    "--apply" => "--apply",
                    "--input" => "--input",
                    "--display" => "--display",
                    "--out" => "--out",
                    "--seam" => "--seam",
                    _ => "--serve-secs",
                });
                i += 1;
                let v = args
                    .get(i)
                    .cloned()
                    .ok_or_else(|| format!("{arg} needs a value"))?;
                match arg {
                    "--from" => {
                        from = Some(ClipboardKind::parse(&v).ok_or_else(|| {
                            format!("--from needs xclip, xsel, wl, x11, or wayland, got {v:?}")
                        })?)
                    }
                    "--apply" => {
                        apply = Some(ClipboardKind::parse(&v).ok_or_else(|| {
                            format!("--apply needs xclip, xsel, wl, x11, or wayland, got {v:?}")
                        })?)
                    }
                    "--input" => input = Some(PathBuf::from(v)),
                    "--display" => display = Some(v),
                    "--out" => out = Some(PathBuf::from(v)),
                    "--seam" => seam = Some(PathBuf::from(v)),
                    _ => {
                        let n: u64 = v.parse().map_err(|_| {
                            format!("--serve-secs needs an integer 1..=86400, got {v:?}")
                        })?;
                        if !(1..=86400).contains(&n) {
                            return Err(format!(
                                "--serve-secs needs an integer 1..=86400, got {v:?}"
                            ));
                        }
                        serve_secs = Some(n);
                    }
                }
            }
            "--execute" => {
                if execute {
                    return Err("--execute given twice".into());
                }
                execute = true;
            }
            other => return Err(format!("unknown clipboard argument {other:?}")),
        }
        i += 1;
    }
    match (from, apply) {
        (Some(_), Some(_)) => Err("clipboard takes either --from or --apply, not both".into()),
        (None, None) => Err(
            "clipboard needs --from xclip|xsel|wl|x11|wayland or --apply xclip|xsel|wl|x11|wayland"
                .into(),
        ),
        (Some(kind), None) => {
            if seam.is_some() {
                return Err("clipboard --seam only applies with --apply".into());
            }
            if serve_secs.is_some() {
                return Err("clipboard --serve-secs only applies with --apply x11|wayland".into());
            }
            if kind.native() && input.is_some() {
                return Err(format!(
                    "clipboard --from {} reads the display itself; --input is refused",
                    kind.label()
                ));
            }
            if !kind.native() && display.is_some() {
                return Err("clipboard --display only applies to x11|wayland".into());
            }
            if execute && out.is_none() {
                return Err("clipboard --execute needs --out FILE".into());
            }
            Ok(ClipboardMode::Intake {
                kind,
                input,
                display,
                out,
                execute,
            })
        }
        (None, Some(kind)) => {
            let seam = seam.ok_or("clipboard --apply needs --seam FILE")?;
            if !kind.native() {
                if input.is_some()
                    || out.is_some()
                    || execute
                    || display.is_some()
                    || serve_secs.is_some()
                {
                    return Err("clipboard --apply for a tool only prints the writer \
                         command; --input/--out/--display/--serve-secs/--execute \
                         do not apply"
                        .into());
                }
            } else if input.is_some() || out.is_some() {
                return Err(format!(
                    "clipboard --apply {} serves the seam itself; \
                     --input/--out do not apply",
                    kind.label()
                ));
            }
            Ok(ClipboardMode::Apply {
                kind,
                seam,
                display,
                serve_secs: serve_secs.unwrap_or(30),
                execute,
            })
        }
    }
}

fn display_spec(display: &Option<String>) -> String {
    display
        .clone()
        .or_else(|| std::env::var("DISPLAY").ok())
        .unwrap_or_else(|| ":0".to_string())
}

fn run_clipboard(args: &[String]) -> ExitCode {
    let mode = match parse_clipboard_args(args) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("crabby-guest-agent clipboard: {e}");
            return ExitCode::from(2);
        }
    };
    match mode {
        ClipboardMode::Apply {
            kind: ClipboardKind::Tool(tool),
            seam,
            ..
        } => match clipboard_apply_plan(tool, &seam) {
            Ok(plan) => {
                println!("{plan}");
                eprintln!(
                    "apply plan only: nothing was run; execute the printed command \
                     to put the seam bytes on the guest clipboard"
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("crabby-guest-agent clipboard: {e}");
                ExitCode::from(1)
            }
        },
        ClipboardMode::Apply {
            kind,
            seam,
            display,
            serve_secs,
            execute,
        } => {
            let data = match read_clipboard_input(Some(&seam)) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("crabby-guest-agent clipboard: {e}");
                    return ExitCode::from(1);
                }
            };
            let format = match validate_clipboard_bytes(&data) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("crabby-guest-agent clipboard: {e}");
                    return ExitCode::from(1);
                }
            };
            let target = match kind {
                ClipboardKind::X11 => format!("CLIPBOARD on {}", display_spec(&display)),
                ClipboardKind::Wayland => format!(
                    "the Wayland selection on {}",
                    display.as_deref().unwrap_or("$WAYLAND_DISPLAY")
                ),
                ClipboardKind::Tool(_) => unreachable!("tool apply handled above"),
            };
            if !execute {
                eprintln!(
                    "dry run: would own {target} and serve {} byte(s) of {} \
                     seam bytes for up to {serve_secs}s; contents not printed; \
                     re-run with --execute to serve",
                    data.len(),
                    format.label()
                );
                return ExitCode::SUCCESS;
            }
            let served = match kind {
                ClipboardKind::X11 => serve_x11_clipboard(
                    &display_spec(&display),
                    &data,
                    Duration::from_secs(serve_secs),
                )
                .map(|st| (st.served, st.refused, st.cleared)),
                ClipboardKind::Wayland => serve_wayland_clipboard(
                    display.as_deref(),
                    &data,
                    Duration::from_secs(serve_secs),
                )
                .map(|st| (st.served, st.refused, st.cleared)),
                ClipboardKind::Tool(_) => unreachable!("tool apply handled above"),
            };
            match served {
                Ok((served, refused, cleared)) => {
                    println!(
                        "served {} byte(s) of {} clipboard on {target}: {served} request(s) \
                         answered, {refused} refused{}",
                        data.len(),
                        format.label(),
                        if cleared {
                            "; another client took the selection"
                        } else {
                            ""
                        }
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("crabby-guest-agent clipboard: {e}");
                    ExitCode::from(1)
                }
            }
        }
        ClipboardMode::Intake {
            kind,
            input,
            display,
            out,
            execute,
        } => {
            let (data, source) = match kind {
                ClipboardKind::X11 => match read_x11_clipboard(&display_spec(&display)) {
                    Ok(d) => (d, "native X11 CLIPBOARD selection".to_string()),
                    Err(e) => {
                        eprintln!("crabby-guest-agent clipboard: {e}");
                        return ExitCode::from(1);
                    }
                },
                ClipboardKind::Wayland => match read_wayland_clipboard(display.as_deref()) {
                    Ok(d) => (d, "native Wayland selection".to_string()),
                    Err(e) => {
                        eprintln!("crabby-guest-agent clipboard: {e}");
                        return ExitCode::from(1);
                    }
                },
                ClipboardKind::Tool(tool) => match read_clipboard_input(input.as_deref()) {
                    Ok(d) => (d, tool.read_command().to_string()),
                    Err(e) => {
                        eprintln!("crabby-guest-agent clipboard: {e}");
                        return ExitCode::from(1);
                    }
                },
            };
            if execute {
                let out = out.as_deref().expect("checked in parse_clipboard_args");
                match write_clipboard_seam(out, &data) {
                    Ok(format) => {
                        println!(
                            "wrote {} byte(s) of {} clipboard from {} to {}",
                            data.len(),
                            format.label(),
                            source,
                            out.display()
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("crabby-guest-agent clipboard: {e}");
                        ExitCode::from(1)
                    }
                }
            } else {
                match validate_clipboard_bytes(&data) {
                    Ok(format) => {
                        eprintln!(
                            "dry run: {} byte(s) of {} clipboard from {}; contents not \
                             printed; re-run with --execute --out FILE to write the seam",
                            data.len(),
                            format.label(),
                            source
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("crabby-guest-agent clipboard: {e}");
                        ExitCode::from(1)
                    }
                }
            }
        }
    }
}

enum DragDropMode {
    Offer {
        dir: PathBuf,
        names: Vec<String>,
        execute: bool,
    },
    Clear {
        dir: PathBuf,
        execute: bool,
    },
    ShowInbox {
        dir: PathBuf,
    },
    SyncDrop {
        dir: PathBuf,
        drop_dir: PathBuf,
        execute: bool,
    },
}

fn parse_drag_drop_args(args: &[String]) -> Result<DragDropMode, String> {
    let mut dir: Option<PathBuf> = None;
    let mut offer: Option<Vec<String>> = None;
    let mut clear = false;
    let mut show_inbox = false;
    let mut sync_drop: Option<PathBuf> = None;
    let mut execute = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--dir" => {
                if dir.is_some() {
                    return Err("--dir given twice".into());
                }
                i += 1;
                let v = args
                    .get(i)
                    .cloned()
                    .ok_or_else(|| "--dir needs a value".to_string())?;
                dir = Some(PathBuf::from(v));
            }
            "--offer" => {
                if offer.is_some() {
                    return Err("--offer given twice".into());
                }
                // Names follow until the next flag; a name
                // starting with "--" would be refused by the
                // name rule anyway, so flag-shaped tokens
                // end the list.
                let mut names = Vec::new();
                while let Some(next) = args.get(i + 1) {
                    if next.starts_with("--") {
                        break;
                    }
                    names.push(next.clone());
                    i += 1;
                }
                if names.is_empty() {
                    return Err("--offer needs at least one file name".into());
                }
                offer = Some(names);
            }
            "--clear" => {
                if clear {
                    return Err("--clear given twice".into());
                }
                clear = true;
            }
            "--show-inbox" => {
                if show_inbox {
                    return Err("--show-inbox given twice".into());
                }
                show_inbox = true;
            }
            "--sync-drop" => {
                if sync_drop.is_some() {
                    return Err("--sync-drop given twice".into());
                }
                i += 1;
                let v = args
                    .get(i)
                    .cloned()
                    .ok_or_else(|| "--sync-drop needs a value".to_string())?;
                sync_drop = Some(PathBuf::from(v));
            }
            "--execute" => {
                if execute {
                    return Err("--execute given twice".into());
                }
                execute = true;
            }
            other => return Err(format!("unknown drag-drop argument {other:?}")),
        }
        i += 1;
    }
    let dir = dir.ok_or("drag-drop needs --dir DIR")?;
    let modes = offer.is_some() as u8 + clear as u8 + show_inbox as u8 + sync_drop.is_some() as u8;
    if modes != 1 {
        return Err(
            "drag-drop takes exactly one of --offer, --clear, --show-inbox, --sync-drop".into(),
        );
    }
    if show_inbox && execute {
        return Err("drag-drop --show-inbox only reads; --execute does not apply".into());
    }
    if let Some(names) = offer {
        // Validate at parse time so a bad name is a usage
        // error (rc2), not a half-written seam.
        crabby_compat::drag_drop::format_drag_names(&names)?;
        Ok(DragDropMode::Offer {
            dir,
            names,
            execute,
        })
    } else if clear {
        Ok(DragDropMode::Clear { dir, execute })
    } else if let Some(drop_dir) = sync_drop {
        Ok(DragDropMode::SyncDrop {
            dir,
            drop_dir,
            execute,
        })
    } else {
        Ok(DragDropMode::ShowInbox { dir })
    }
}

fn run_drag_drop(args: &[String]) -> ExitCode {
    let mode = match parse_drag_drop_args(args) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("crabby-guest-agent drag-drop: {e}");
            return ExitCode::from(2);
        }
    };
    match mode {
        DragDropMode::ShowInbox { dir } => match read_drag_inbox(&dir) {
            Ok(names) => {
                for name in &names {
                    println!("{name}");
                }
                eprintln!(
                    "{} recorded host offer name(s) in {}; names only, nothing materialized",
                    names.len(),
                    dir.display()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("crabby-guest-agent drag-drop: {e}");
                ExitCode::from(1)
            }
        },
        DragDropMode::Offer {
            dir,
            names,
            execute,
        } => {
            if execute {
                match write_drag_outbox(&dir, &names) {
                    Ok(()) => {
                        println!(
                            "recorded {} drag-drop offer name(s) in {}/outbox",
                            names.len(),
                            dir.display()
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("crabby-guest-agent drag-drop: {e}");
                        ExitCode::from(1)
                    }
                }
            } else {
                for name in &names {
                    println!("{name}");
                }
                eprintln!(
                    "dry run: {} valid offer name(s); re-run with --execute to write {}/outbox",
                    names.len(),
                    dir.display()
                );
                ExitCode::SUCCESS
            }
        }
        DragDropMode::Clear { dir, execute } => {
            if execute {
                match write_drag_outbox(&dir, &[]) {
                    Ok(()) => {
                        println!("cleared drag-drop offer in {}/outbox", dir.display());
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("crabby-guest-agent drag-drop: {e}");
                        ExitCode::from(1)
                    }
                }
            } else {
                eprintln!(
                    "dry run: would clear {}/outbox; re-run with --execute",
                    dir.display()
                );
                ExitCode::SUCCESS
            }
        }
        DragDropMode::SyncDrop {
            dir,
            drop_dir,
            execute,
        } => {
            // Counts only, never names or contents: the
            // drop directory is the operator's own, but a
            // sync run on a timer should not spray file
            // names into logs.
            if execute {
                match sync_drop_dir(&dir, &drop_dir) {
                    Ok(report) => {
                        println!(
                            "synced drag-drop: offered {} name(s) ({} skipped, outbox {}), \
                             received {} name(s) (received.names {})",
                            report.offered,
                            report.skipped,
                            if report.changed {
                                "changed"
                            } else {
                                "unchanged"
                            },
                            report.received,
                            if report.received_changed {
                                "changed"
                            } else {
                                "unchanged"
                            },
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("crabby-guest-agent drag-drop: {e}");
                        ExitCode::from(1)
                    }
                }
            } else {
                match plan_drop_sync(&dir, &drop_dir) {
                    Ok(plan) => {
                        let outbox_plan = if !plan.changed {
                            format!("{}/outbox already matches", dir.display())
                        } else if plan.offered == 0 {
                            format!("would clear {}/outbox", dir.display())
                        } else {
                            format!(
                                "would offer {} name(s) in {}/outbox",
                                plan.offered,
                                dir.display()
                            )
                        };
                        eprintln!(
                            "dry run: scan of {}: {} offerable name(s), {} skipped; \
                             {outbox_plan}; {} received name(s), received.names {}; \
                             re-run with --execute",
                            drop_dir.display(),
                            plan.offered,
                            plan.skipped,
                            plan.received,
                            if plan.received_changed {
                                "would change"
                            } else {
                                "unchanged"
                            },
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("crabby-guest-agent drag-drop: {e}");
                        ExitCode::from(1)
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowControlBackend {
    X11,
    Wayland,
    Hyprland,
}

struct WindowControlArgs {
    backend: WindowControlBackend,
    /// X11: always resolved (--display or $DISPLAY).
    /// Wayland: as given; `None` lets the apply resolve
    /// $WAYLAND_DISPLAY / the default socket itself.
    /// Hyprland: always `None` (--display is refused).
    display: Option<String>,
    requests: Vec<(WindowControlAction, u32)>,
    wayland_requests: Vec<WaylandWindowControlRequest>,
    hyprland_requests: Vec<HyprlandWindowControlRequest>,
    /// Hyprland only: `--hyprctl-bin PATH` as given; `None`
    /// lets the apply use `hyprctl` on `$PATH`.
    hyprctl_bin: Option<PathBuf>,
    execute: bool,
}

/// One `--request focus:ID` / `--request close:ID` value.
/// The id must be canonical decimal — no sign, spaces, hex,
/// or leading zeros — nonzero, and fit a `u32`; anything
/// else is a usage error, never a guessed window.
fn parse_window_control_request(v: &str) -> Result<(WindowControlAction, u32), String> {
    let bad =
        || format!("--request needs focus:ID or close:ID with a decimal window id, got {v:?}");
    let (action, id) = v.split_once(':').ok_or_else(bad)?;
    let action = WindowControlAction::parse(action).map_err(|_| bad())?;
    if id.is_empty()
        || !id.bytes().all(|b| b.is_ascii_digit())
        || (id.len() > 1 && id.starts_with('0'))
    {
        return Err(bad());
    }
    let id: u32 = id.parse().map_err(|_| bad())?;
    if id == 0 {
        return Err(format!("--request window id must be nonzero, got {v:?}"));
    }
    Ok((action, id))
}

fn parse_window_control_args(
    args: &[String],
    env_display: Option<String>,
) -> Result<WindowControlArgs, String> {
    let mut backend: Option<WindowControlBackend> = None;
    let mut display: Option<String> = None;
    let mut hyprctl_bin: Option<PathBuf> = None;
    // Each request with its paired --title, if any. Pairing
    // is structural: --title is only accepted immediately
    // after a --request value, so a title can never drift
    // onto the wrong request.
    let mut entries: Vec<(WindowControlAction, u32, Option<String>)> = Vec::new();
    let mut execute = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--apply" | "--display" | "--hyprctl-bin" | "--request" | "--title" => {
                // --request/--title are the repeatable flags;
                // the others may not repeat.
                if arg == "--apply" && backend.is_some() {
                    return Err("--apply given twice".into());
                }
                if arg == "--display" && display.is_some() {
                    return Err("--display given twice".into());
                }
                if arg == "--hyprctl-bin" && hyprctl_bin.is_some() {
                    return Err("--hyprctl-bin given twice".into());
                }
                i += 1;
                let v = args
                    .get(i)
                    .cloned()
                    .ok_or_else(|| format!("{arg} needs a value"))?;
                match arg {
                    "--apply" => {
                        backend = Some(match v.as_str() {
                            "x11" => WindowControlBackend::X11,
                            "wayland" => WindowControlBackend::Wayland,
                            "hyprland" => WindowControlBackend::Hyprland,
                            _ => {
                                return Err(format!(
                                    "--apply needs x11, wayland, or hyprland, got {v:?}"
                                ))
                            }
                        });
                    }
                    "--display" => {
                        if v.trim().is_empty() {
                            return Err("--display needs a display name, got an empty value".into());
                        }
                        display = Some(v);
                    }
                    "--hyprctl-bin" => {
                        if v.trim().is_empty() {
                            return Err(
                                "--hyprctl-bin needs a binary path, got an empty value".into()
                            );
                        }
                        hyprctl_bin = Some(PathBuf::from(v));
                    }
                    "--request" => {
                        let (action, id) = parse_window_control_request(&v)?;
                        entries.push((action, id, None));
                    }
                    _ => {
                        // --title pairs with the --request
                        // immediately before it: the previous
                        // argv pair must be that request, and
                        // it must not already carry a title.
                        let paired = i >= 3
                            && args[i - 3] == "--request"
                            && entries.last().is_some_and(|e| e.2.is_none());
                        if !paired {
                            return Err("--title must immediately follow its --request".into());
                        }
                        if v.is_empty() || v.chars().any(char::is_control) {
                            return Err(
                                "--title needs a non-empty title without control characters".into(),
                            );
                        }
                        entries.last_mut().expect("paired entry").2 = Some(v);
                    }
                }
            }
            "--execute" => {
                if execute {
                    return Err("--execute given twice".into());
                }
                execute = true;
            }
            other => return Err(format!("unknown window-control argument {other:?}")),
        }
        i += 1;
    }
    let backend =
        backend.ok_or("window-control needs --apply x11, --apply wayland, or --apply hyprland")?;
    if entries.is_empty() {
        return Err("window-control needs at least one --request focus:ID or close:ID".into());
    }
    if entries.len() > MAX_WINDOW_CONTROL_REQUESTS {
        return Err(format!(
            "{} window-control requests, over the {MAX_WINDOW_CONTROL_REQUESTS} cap",
            entries.len()
        ));
    }
    match backend {
        WindowControlBackend::X11 => {
            if entries.iter().any(|e| e.2.is_some()) {
                return Err("--title only applies with --apply wayland or --apply hyprland".into());
            }
            if hyprctl_bin.is_some() {
                return Err("--hyprctl-bin only applies with --apply hyprland".into());
            }
            let display = display
                .or(env_display)
                .ok_or("window-control needs --display DISPLAY or $DISPLAY set")?;
            Ok(WindowControlArgs {
                backend,
                display: Some(display),
                requests: entries.into_iter().map(|(a, id, _)| (a, id)).collect(),
                wayland_requests: Vec::new(),
                hyprland_requests: Vec::new(),
                hyprctl_bin: None,
                execute,
            })
        }
        WindowControlBackend::Wayland => {
            if hyprctl_bin.is_some() {
                return Err("--hyprctl-bin only applies with --apply hyprland".into());
            }
            let wayland_requests = titled_entries(entries, "wayland")?
                .into_iter()
                .map(|(action, id, title)| WaylandWindowControlRequest { action, id, title })
                .collect();
            Ok(WindowControlArgs {
                backend,
                display,
                requests: Vec::new(),
                wayland_requests,
                hyprland_requests: Vec::new(),
                hyprctl_bin: None,
                execute,
            })
        }
        WindowControlBackend::Hyprland => {
            if display.is_some() {
                return Err(
                    "--display only applies with --apply x11 or --apply wayland; \
                     hyprctl finds the compositor itself"
                        .into(),
                );
            }
            let hyprland_requests = titled_entries(entries, "hyprland")?
                .into_iter()
                .map(|(action, id, title)| HyprlandWindowControlRequest { action, id, title })
                .collect();
            Ok(WindowControlArgs {
                backend,
                display: None,
                requests: Vec::new(),
                wayland_requests: Vec::new(),
                hyprland_requests,
                hyprctl_bin,
                execute,
            })
        }
    }
}

/// Title-matched backends (wayland, hyprland): every
/// request needs its exact title, and a repeated action+id
/// is refused rather than applied twice.
fn titled_entries(
    entries: Vec<(WindowControlAction, u32, Option<String>)>,
    backend_label: &str,
) -> Result<Vec<(WindowControlAction, u32, String)>, String> {
    let mut titled: Vec<(WindowControlAction, u32, String)> = Vec::with_capacity(entries.len());
    for (action, id, title) in entries {
        let title = title.ok_or_else(|| {
            format!(
                "window-control --apply {backend_label} needs --title TITLE \
                 immediately after each --request"
            )
        })?;
        if titled.iter().any(|(a, i, _)| *a == action && *i == id) {
            return Err(format!(
                "duplicate window-control request {}:{id}",
                action.label()
            ));
        }
        titled.push((action, id, title));
    }
    Ok(titled)
}

fn run_window_control(args: &[String]) -> ExitCode {
    let env_display = std::env::var("DISPLAY")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let parsed = match parse_window_control_args(args, env_display) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("crabby-guest-agent window-control: {e}");
            return ExitCode::from(2);
        }
    };
    if !parsed.execute {
        match parsed.backend {
            WindowControlBackend::X11 => {
                for (action, id) in &parsed.requests {
                    println!(
                        "dry run: would {} window {} on {} via a native X11/EWMH client message",
                        action.label(),
                        id,
                        parsed.display.as_deref().unwrap_or("$DISPLAY")
                    );
                }
                eprintln!(
                    "dry run: {} window-control request(s); nothing connected; \
                     re-run with --execute to apply",
                    parsed.requests.len()
                );
            }
            WindowControlBackend::Wayland => {
                // Title length only: titles are announced to
                // the host, but counts/lengths are this
                // binary's printing style.
                for req in &parsed.wayland_requests {
                    println!(
                        "dry run: would {} window {} (title {} chars) on {} via a native \
                         Wayland foreign-toplevel request matched by exact title",
                        req.action.label(),
                        req.id,
                        req.title.chars().count(),
                        parsed.display.as_deref().unwrap_or("$WAYLAND_DISPLAY")
                    );
                }
                eprintln!(
                    "dry run: {} window-control request(s); nothing connected; \
                     re-run with --execute to apply",
                    parsed.wayland_requests.len()
                );
            }
            WindowControlBackend::Hyprland => {
                // Title length only, as for wayland.
                let bin = parsed
                    .hyprctl_bin
                    .as_deref()
                    .map(|b| b.display().to_string())
                    .unwrap_or_else(|| "hyprctl".to_string());
                for req in &parsed.hyprland_requests {
                    println!(
                        "dry run: would {} window {} (title {} chars) via {} dispatch {} \
                         matched by exact title",
                        req.action.label(),
                        req.id,
                        req.title.chars().count(),
                        bin,
                        match req.action {
                            WindowControlAction::Focus => "focuswindow",
                            WindowControlAction::Close => "closewindow",
                        }
                    );
                }
                eprintln!(
                    "dry run: {} window-control request(s); nothing spawned; \
                     re-run with --execute to apply",
                    parsed.hyprland_requests.len()
                );
            }
        }
        return ExitCode::SUCCESS;
    }
    let report = match parsed.backend {
        WindowControlBackend::X11 => apply_x11_window_control(
            parsed.display.as_deref().expect("x11 display resolved"),
            &parsed.requests,
        ),
        WindowControlBackend::Wayland => {
            apply_wayland_window_control(parsed.display.as_deref(), &parsed.wayland_requests)
        }
        WindowControlBackend::Hyprland => {
            apply_hyprland_window_control(parsed.hyprctl_bin.as_deref(), &parsed.hyprland_requests)
        }
    };
    match report {
        Ok(report) => {
            // Counts only; a refused unknown/duplicate is
            // reported, not a failure.
            println!(
                "window-control applied={} refused={}",
                report.applied, report.refused_unknown
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("crabby-guest-agent window-control: {e}");
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let args = match utf8_args(raw.into_iter()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-guest-agent: {e}");
            return ExitCode::from(2);
        }
    };
    if args.first().map(String::as_str) == Some("feed") {
        return run_feed(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("clipboard") {
        return run_clipboard(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("drag-drop") {
        return run_drag_drop(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("window-control") {
        return run_window_control(&args[1..]);
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        if args.len() == 1 {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        eprintln!("crabby-guest-agent: --help takes no other arguments");
        return ExitCode::from(2);
    }
    let args = match parse_args(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-guest-agent: {e}");
            return ExitCode::from(2);
        }
    };

    let env = probe_environment();
    if args.probe {
        println!("display: {}", env.display.label());
        match &env.virtio_port {
            Some(p) => println!("virtio-serial port: {}", p.display()),
            None => println!("virtio-serial port: absent ({DEFAULT_DEVICE_PATH})"),
        }
        println!(
            "offered caps with configured seams: {}",
            caps_label(offered_caps(&args.config))
        );
        return ExitCode::SUCCESS;
    }

    let target = match &args.socket {
        Some(s) => format!("unix socket {}", s.display()),
        None => format!(
            "virtio-serial device {}",
            args.device
                .as_deref()
                .unwrap_or_else(|| std::path::Path::new(DEFAULT_DEVICE_PATH))
                .display()
        ),
    };
    if !args.execute {
        println!("dry run: would connect to {target}");
        println!("agent name: {}", args.config.agent_name);
        println!("offered caps: {}", caps_label(offered_caps(&args.config)));
        println!(
            "windows feed: {}",
            args.config
                .windows_feed
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "none (windows cap not offered)".into())
        );
        println!(
            "window control file: {}",
            args.config
                .window_control_file
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "none (window-control cap not offered)".into())
        );
        println!(
            "clipboard file: {}",
            args.config
                .clipboard_file
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "none (clipboard cap not offered)".into())
        );
        println!(
            "drag-drop dir: {}",
            args.config
                .drag_drop_dir
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "none (drag-drop cap not offered)".into())
        );
        println!(
            "file inbox: {}",
            args.config
                .file_inbox_dir
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "none (host files not received)".into())
        );
        println!(
            "file outbox: {}",
            args.config
                .file_outbox_dir
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "none (no files offered to host)".into())
        );
        if args.config.file_inbox_dir.is_some() || args.config.file_outbox_dir.is_some() {
            println!("file max bytes: {}", args.config.file_max_bytes);
        }
        println!("re-run with --execute to serve the session");
        return ExitCode::SUCCESS;
    }

    let deadline = args.config.max_runtime.map(|max| Instant::now() + max);
    loop {
        let mut config = args.config.clone();
        if let Some(deadline) = deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                println!("max runtime reached; stopping");
                return ExitCode::SUCCESS;
            }
            config.max_runtime = Some(remaining);
        }
        let session =
            connect(&args).and_then(|(reader, writer)| run_guest_agent(reader, writer, &config));
        match session {
            Ok(report) => {
                println!(
                    "session ended: {} (negotiated caps {}, heartbeats {}, \
                     window messages {}, window-control requests {}, refused {}, errors {}, clipboard sent {}, received {}, \
                     windows-feed error transitions {}, clipboard error transitions {}, drag offers sent {}, received {}, drag-drop error transitions {}, files sent {}, received {}, file error transitions {}, retained for resume {:?}, sent resumed from {:?})",
                    report.end_reason.label(),
                    caps_label(report.negotiated_caps),
                    report.heartbeats_sent,
                    report.window_messages_sent,
                    report.window_control_requests,
                    report.window_control_refused,
                    report.window_control_errors,
                    report.clipboard_sent,
                    report.clipboard_received,
                    report.windows_feed_errors,
                    report.clipboard_errors,
                    report.drag_offers_sent,
                    report.drag_offers_received,
                    report.drag_drop_errors,
                    report.files_sent,
                    report.files_received,
                    report.file_errors,
                    report.files_retained_for_resume,
                    report.files_sent_resumed_from,
                );
                if report.end_reason == EndReason::HostShutdown
                    || report.end_reason == EndReason::MaxRuntime
                    || args.reconnect.is_zero()
                {
                    return ExitCode::SUCCESS;
                }
            }
            Err(e) => {
                eprintln!("crabby-guest-agent: {e}");
                if args.reconnect.is_zero() {
                    return ExitCode::from(1);
                }
            }
        }
        let sleep = reconnect_sleep(args.reconnect, deadline, Instant::now());
        if sleep.is_zero() {
            println!("max runtime reached; stopping");
            return ExitCode::SUCCESS;
        }
        println!("reconnecting in {sleep:?}");
        std::thread::sleep(sleep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn connect_refuses_symlinked_socket_and_non_device() {
        let dir =
            std::env::temp_dir().join(format!("crabby-guest-agent-connect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Symlink to a real listening socket: refused, and
        // nothing connects to the listener.
        let real = dir.join("real.sock");
        let listener = std::os::unix::net::UnixListener::bind(&real).unwrap();
        listener.set_nonblocking(true).unwrap();
        let link = dir.join("link.sock");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let args = Args {
            socket: Some(link),
            device: None,
            config: GuestAgentConfig::default(),
            reconnect: Duration::ZERO,
            probe: false,
            execute: true,
        };
        let err = connect(&args).err().expect("symlinked socket refused");
        assert!(err.contains("symlink"), "{err}");
        assert!(listener.accept().is_err(), "nothing connected");
        // Device open: regular file and fifo refuse without
        // blocking; a symlink to a character device (the
        // /dev/virtio-ports shape) opens.
        let regular = dir.join("regular");
        std::fs::write(&regular, b"x").unwrap();
        assert!(open_device(&regular).is_err());
        let fifo = dir.join("pipe");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        assert!(open_device(&fifo).is_err());
        let dev_link = dir.join("port");
        std::os::unix::fs::symlink("/dev/null", &dev_link).unwrap();
        assert!(open_device(&dev_link).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconnect_sleep_respects_max_secs_deadline() {
        let now = Instant::now();
        assert_eq!(
            reconnect_sleep(Duration::from_secs(60), None, now),
            Duration::from_secs(60)
        );
        assert_eq!(
            reconnect_sleep(
                Duration::from_secs(60),
                Some(now + Duration::from_secs(5)),
                now
            ),
            Duration::from_secs(5),
            "capped at remaining runtime"
        );
        assert_eq!(
            reconnect_sleep(Duration::from_secs(5), Some(now), now),
            Duration::ZERO,
            "deadline reached: no sleep"
        );
    }

    #[test]
    fn feed_args_parse_and_refuse() {
        let ok = parse_feed_args(&[
            "--from".into(),
            "sway".into(),
            "--out".into(),
            "/tmp/feed".into(),
            "--execute".into(),
        ])
        .unwrap();
        assert_eq!(ok.source, FeedKind::Piped(FeedSource::Sway));
        assert!(ok.execute);
        let ok = parse_feed_args(&[
            "--from".into(),
            "wayland".into(),
            "--display".into(),
            "wayland-1".into(),
        ])
        .unwrap();
        assert_eq!(ok.source, FeedKind::Wayland);
        assert_eq!(ok.display.as_deref(), Some("wayland-1"));
        for bad in [
            vec!["--out".into(), "/tmp/feed".into()],
            vec![
                "--from".into(),
                "x11".into(),
                "--input".into(),
                "/tmp/x".into(),
            ],
            vec![
                "--from".into(),
                "wayland".into(),
                "--input".into(),
                "/tmp/x".into(),
            ],
            vec![
                "--from".into(),
                "wmctrl".into(),
                "--display".into(),
                ":0".into(),
            ],
            vec!["--from".into(), "wmctrl".into(), "--execute".into()],
            vec![
                "--from".into(),
                "wmctrl".into(),
                "--from".into(),
                "sway".into(),
            ],
            vec!["--from".into(), "wmctrl".into(), "--bogus".into()],
            vec!["--from".into()],
        ] {
            assert!(parse_feed_args(&bad).is_err(), "must refuse {bad:?}");
        }
    }

    #[test]
    fn drag_drop_args_parse_and_refuse() {
        let ok = parse_drag_drop_args(&[
            "--dir".into(),
            "/tmp/drag".into(),
            "--offer".into(),
            "a.txt".into(),
            "b.png".into(),
            "--execute".into(),
        ])
        .unwrap();
        match ok {
            DragDropMode::Offer { names, execute, .. } => {
                assert_eq!(names, vec!["a.txt".to_string(), "b.png".into()]);
                assert!(execute);
            }
            _ => panic!("expected offer mode"),
        }
        let ok = parse_drag_drop_args(&[
            "--dir".into(),
            "/tmp/drag".into(),
            "--sync-drop".into(),
            "/tmp/drop".into(),
        ])
        .unwrap();
        match ok {
            DragDropMode::SyncDrop {
                dir,
                drop_dir,
                execute,
            } => {
                assert_eq!(dir, PathBuf::from("/tmp/drag"));
                assert_eq!(drop_dir, PathBuf::from("/tmp/drop"));
                assert!(!execute, "dry run by default");
            }
            _ => panic!("expected sync-drop mode"),
        }
        let ok = parse_drag_drop_args(&[
            "--sync-drop".into(),
            "/tmp/drop".into(),
            "--execute".into(),
            "--dir".into(),
            "/tmp/drag".into(),
        ])
        .unwrap();
        match ok {
            DragDropMode::SyncDrop { execute, .. } => assert!(execute),
            _ => panic!("expected sync-drop mode"),
        }
        for bad in [
            vec!["--offer".into(), "a.txt".into()],
            vec!["--dir".into(), "/tmp/drag".into()],
            vec![
                "--dir".into(),
                "/tmp/drag".into(),
                "--offer".into(),
                "dir/evil.txt".into(),
            ],
            vec![
                "--dir".into(),
                "/tmp/drag".into(),
                "--clear".into(),
                "--show-inbox".into(),
            ],
            vec![
                "--dir".into(),
                "/tmp/drag".into(),
                "--show-inbox".into(),
                "--execute".into(),
            ],
            vec!["--dir".into(), "/tmp/drag".into(), "--bogus".into()],
            vec!["--dir".into()],
            // --sync-drop: exactly one mode, value
            // required, never repeated, --dir required.
            vec!["--sync-drop".into(), "/tmp/drop".into()],
            vec![
                "--dir".into(),
                "/tmp/drag".into(),
                "--sync-drop".into(),
                "/tmp/drop".into(),
                "--clear".into(),
            ],
            vec![
                "--dir".into(),
                "/tmp/drag".into(),
                "--sync-drop".into(),
                "/tmp/drop".into(),
                "--show-inbox".into(),
            ],
            vec![
                "--dir".into(),
                "/tmp/drag".into(),
                "--offer".into(),
                "a.txt".into(),
                "--sync-drop".into(),
                "/tmp/drop".into(),
            ],
            vec![
                "--dir".into(),
                "/tmp/drag".into(),
                "--sync-drop".into(),
                "/tmp/drop".into(),
                "--sync-drop".into(),
                "/tmp/drop2".into(),
            ],
            vec!["--dir".into(), "/tmp/drag".into(), "--sync-drop".into()],
            vec![
                "--dir".into(),
                "/tmp/drag".into(),
                "--sync-drop".into(),
                "/tmp/drop".into(),
                "--execute".into(),
                "--execute".into(),
            ],
        ] {
            assert!(parse_drag_drop_args(&bad).is_err(), "must refuse {bad:?}");
        }
        let args = parse_args(&["--drag-drop-dir".to_string(), "/tmp/drag".to_string()]).unwrap();
        assert_eq!(
            args.config.drag_drop_dir.as_deref(),
            Some(std::path::Path::new("/tmp/drag"))
        );
    }

    #[test]
    fn file_transfer_args_parse_and_refuse() {
        let args = parse_args(&[
            "--file-inbox".into(),
            "/tmp/in".into(),
            "--file-outbox".into(),
            "/tmp/out".into(),
            "--file-max-mib".into(),
            "16".into(),
        ])
        .unwrap();
        assert_eq!(
            args.config.file_inbox_dir.as_deref(),
            Some(std::path::Path::new("/tmp/in"))
        );
        assert_eq!(
            args.config.file_outbox_dir.as_deref(),
            Some(std::path::Path::new("/tmp/out"))
        );
        assert_eq!(args.config.file_max_bytes, 16 * 1024 * 1024);
        for bad in [
            vec![
                "--file-inbox".into(),
                "/tmp/in".into(),
                "--file-inbox".into(),
                "/tmp/in2".into(),
            ],
            vec!["--file-outbox".into()],
            vec!["--file-max-mib".into(), "16".into()],
            vec![
                "--file-inbox".into(),
                "/tmp/in".into(),
                "--file-max-mib".into(),
                "0".into(),
            ],
            vec![
                "--file-inbox".into(),
                "/tmp/in".into(),
                "--file-max-mib".into(),
                "513".into(),
            ],
            vec![
                "--file-inbox".into(),
                "/tmp/same".into(),
                "--file-outbox".into(),
                "/tmp/same".into(),
            ],
        ] {
            assert!(parse_args(&bad).is_err(), "must refuse {bad:?}");
        }
    }

    #[test]
    fn clipboard_args_parse_and_refuse() {
        let ok = parse_clipboard_args(&[
            "--from".into(),
            "x11".into(),
            "--display".into(),
            ":1".into(),
            "--out".into(),
            "/tmp/seam".into(),
            "--execute".into(),
        ])
        .unwrap();
        match ok {
            ClipboardMode::Intake {
                kind,
                display,
                execute,
                ..
            } => {
                assert_eq!(kind, ClipboardKind::X11);
                assert_eq!(display.as_deref(), Some(":1"));
                assert!(execute);
            }
            _ => panic!("expected intake mode"),
        }
        let ok = parse_clipboard_args(&[
            "--apply".into(),
            "x11".into(),
            "--seam".into(),
            "/tmp/seam".into(),
            "--serve-secs".into(),
            "60".into(),
            "--execute".into(),
        ])
        .unwrap();
        match ok {
            ClipboardMode::Apply {
                kind,
                serve_secs,
                execute,
                ..
            } => {
                assert_eq!(kind, ClipboardKind::X11);
                assert_eq!(serve_secs, 60);
                assert!(execute);
            }
            _ => panic!("expected apply mode"),
        }
        let ok = parse_clipboard_args(&[
            "--apply".into(),
            "wayland".into(),
            "--seam".into(),
            "/tmp/seam".into(),
            "--display".into(),
            "wayland-1".into(),
            "--execute".into(),
        ])
        .unwrap();
        match ok {
            ClipboardMode::Apply {
                kind,
                display,
                serve_secs,
                execute,
                ..
            } => {
                assert_eq!(kind, ClipboardKind::Wayland);
                assert_eq!(display.as_deref(), Some("wayland-1"));
                assert_eq!(serve_secs, 30);
                assert!(execute);
            }
            _ => panic!("expected apply mode"),
        }
        for bad in [
            vec!["--from".into(), "bogus".into()],
            vec![
                "--from".into(),
                "x11".into(),
                "--input".into(),
                "/tmp/x".into(),
            ],
            vec![
                "--from".into(),
                "wayland".into(),
                "--input".into(),
                "/tmp/x".into(),
            ],
            vec![
                "--apply".into(),
                "wayland".into(),
                "--seam".into(),
                "/tmp/seam".into(),
                "--out".into(),
                "/tmp/x".into(),
            ],
            vec![
                "--from".into(),
                "xclip".into(),
                "--display".into(),
                ":0".into(),
            ],
            vec![
                "--apply".into(),
                "xclip".into(),
                "--seam".into(),
                "/tmp/seam".into(),
                "--execute".into(),
            ],
            vec![
                "--apply".into(),
                "x11".into(),
                "--seam".into(),
                "/tmp/seam".into(),
                "--serve-secs".into(),
                "0".into(),
            ],
            vec![
                "--apply".into(),
                "x11".into(),
                "--seam".into(),
                "/tmp/seam".into(),
                "--out".into(),
                "/tmp/x".into(),
            ],
            vec!["--from".into(), "x11".into(), "--from".into(), "wl".into()],
        ] {
            assert!(parse_clipboard_args(&bad).is_err(), "must refuse {bad:?}");
        }
    }

    #[test]
    fn handshake_secs_flag_parses() {
        let args = parse_args(&["--handshake-secs".to_string(), "7".to_string()]).unwrap();
        assert_eq!(args.config.handshake_timeout, Duration::from_secs(7));
    }

    #[test]
    fn window_control_args_parse_and_refuse() {
        let args = parse_args(&[
            "--windows-feed".into(),
            "/tmp/feed".into(),
            "--window-control-file".into(),
            "/tmp/control".into(),
        ])
        .unwrap();
        assert_eq!(
            args.config.window_control_file.as_deref(),
            Some(std::path::Path::new("/tmp/control"))
        );
        assert!(caps_label(offered_caps(&args.config)).contains("window-control"));
        for bad in [
            // Needs --windows-feed.
            vec!["--window-control-file".into(), "/tmp/control".into()],
            // Given twice.
            vec![
                "--windows-feed".into(),
                "/tmp/feed".into(),
                "--window-control-file".into(),
                "/tmp/control".into(),
                "--window-control-file".into(),
                "/tmp/control2".into(),
            ],
            // Missing value.
            vec![
                "--windows-feed".into(),
                "/tmp/feed".into(),
                "--window-control-file".into(),
            ],
        ] {
            assert!(parse_args(&bad).is_err(), "must refuse {bad:?}");
        }
    }

    #[test]
    fn window_control_subcommand_args_parse_and_refuse() {
        let ok = parse_window_control_args(
            &[
                "--apply".into(),
                "x11".into(),
                "--display".into(),
                ":0".into(),
                "--request".into(),
                "focus:513".into(),
                "--request".into(),
                "close:514".into(),
            ],
            None,
        )
        .unwrap();
        assert_eq!(ok.display.as_deref(), Some(":0"));
        assert_eq!(
            ok.requests,
            vec![
                (WindowControlAction::Focus, 513),
                (WindowControlAction::Close, 514),
            ],
            "request order is preserved"
        );
        assert!(!ok.execute, "dry run by default");
        // $DISPLAY supplies the display when --display is
        // absent; the largest u32 id is accepted.
        let ok = parse_window_control_args(
            &[
                "--apply".into(),
                "x11".into(),
                "--request".into(),
                "focus:4294967295".into(),
                "--execute".into(),
            ],
            Some(":1".into()),
        )
        .unwrap();
        assert_eq!(ok.display.as_deref(), Some(":1"));
        assert!(ok.execute);
        for bad in [
            // Missing --apply / missing --request.
            vec!["--request".into(), "focus:1".into()],
            vec!["--apply".into(), "x11".into()],
            // Only x11/wayland/hyprland are supported.
            vec![
                "--apply".into(),
                "sway".into(),
                "--request".into(),
                "focus:1".into(),
            ],
            // Repeated non-repeatable flags.
            vec![
                "--apply".into(),
                "x11".into(),
                "--apply".into(),
                "x11".into(),
                "--request".into(),
                "focus:1".into(),
            ],
            vec![
                "--apply".into(),
                "x11".into(),
                "--display".into(),
                ":0".into(),
                "--display".into(),
                ":1".into(),
                "--request".into(),
                "focus:1".into(),
            ],
            vec![
                "--apply".into(),
                "x11".into(),
                "--request".into(),
                "focus:1".into(),
                "--execute".into(),
                "--execute".into(),
            ],
            // Missing values and unknown flags.
            vec!["--apply".into()],
            vec!["--apply".into(), "x11".into(), "--request".into()],
            vec![
                "--apply".into(),
                "x11".into(),
                "--request".into(),
                "focus:1".into(),
                "--bogus".into(),
            ],
            // No --display and no $DISPLAY.
            vec![
                "--apply".into(),
                "x11".into(),
                "--request".into(),
                "focus:1".into(),
            ],
        ] {
            assert!(
                parse_window_control_args(&bad, None).is_err(),
                "must refuse {bad:?}"
            );
        }
        // The unsupported-backend refusal names all
        // supported backends.
        let err = parse_window_control_args(
            &[
                "--apply".into(),
                "sway".into(),
                "--request".into(),
                "focus:1".into(),
            ],
            Some(":0".into()),
        )
        .err()
        .expect("sway apply must refuse");
        assert!(
            err.contains("x11") && err.contains("wayland") && err.contains("hyprland"),
            "{err}"
        );
        // Malformed request values: non-canonical ids are
        // usage errors, never guessed windows.
        for bad_request in [
            "focus:0",
            "focus:",
            "focus",
            "focus:+5",
            "focus: 5",
            "focus:5 ",
            "focus:0x10",
            "focus:0123",
            "focus:4294967296",
            "focus:5:6",
            "raise:5",
            "FOCUS:5",
            ":5",
        ] {
            let args = vec![
                "--apply".into(),
                "x11".into(),
                "--display".into(),
                ":0".into(),
                "--request".into(),
                bad_request.into(),
            ];
            assert!(
                parse_window_control_args(&args, None).is_err(),
                "must refuse --request {bad_request:?}"
            );
        }
        // Over the request cap.
        let mut args = vec![
            "--apply".into(),
            "x11".into(),
            "--display".into(),
            ":0".into(),
        ];
        for _ in 0..=MAX_WINDOW_CONTROL_REQUESTS {
            args.push("--request".into());
            args.push("focus:1".into());
        }
        assert!(parse_window_control_args(&args, None).is_err());
    }

    #[test]
    fn window_control_dry_run_connects_nothing_and_execute_failure_is_rc1() {
        // Display :999 has no server in the test
        // environment: dry run still succeeds (it connects
        // nothing), while --execute fails as a runtime
        // error (rc1), not a usage error (rc2).
        let plan = run_window_control(&[
            "--apply".into(),
            "x11".into(),
            "--display".into(),
            ":999".into(),
            "--request".into(),
            "focus:1".into(),
        ]);
        assert_eq!(plan, ExitCode::SUCCESS);
        let failed = run_window_control(&[
            "--apply".into(),
            "x11".into(),
            "--display".into(),
            ":999".into(),
            "--request".into(),
            "focus:1".into(),
            "--execute".into(),
        ]);
        assert_eq!(failed, ExitCode::from(1));
        // Wayland: dry run connects nothing; --execute
        // against a nonexistent socket is rc1, not rc2.
        let plan = run_window_control(&[
            "--apply".into(),
            "wayland".into(),
            "--display".into(),
            "/nonexistent/crabby-wayland.sock".into(),
            "--request".into(),
            "focus:1".into(),
            "--title".into(),
            "No Such Window".into(),
        ]);
        assert_eq!(plan, ExitCode::SUCCESS);
        let failed = run_window_control(&[
            "--apply".into(),
            "wayland".into(),
            "--display".into(),
            "/nonexistent/crabby-wayland.sock".into(),
            "--request".into(),
            "focus:1".into(),
            "--title".into(),
            "No Such Window".into(),
            "--execute".into(),
        ]);
        assert_eq!(failed, ExitCode::from(1));
    }
    #[test]
    fn window_control_wayland_args_parse_and_refuse() {
        // Each --request pairs with the --title immediately
        // after it; display stays unresolved (None) so the
        // apply can fall back to $WAYLAND_DISPLAY.
        let ok = parse_window_control_args(
            &[
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:513".into(),
                "--title".into(),
                "Native Wayland".into(),
                "--request".into(),
                "close:514".into(),
                "--title".into(),
                "Other Window".into(),
            ],
            None,
        )
        .unwrap();
        assert_eq!(ok.display, None);
        assert!(ok.requests.is_empty());
        assert_eq!(ok.wayland_requests.len(), 2);
        assert_eq!(ok.wayland_requests[0].action, WindowControlAction::Focus);
        assert_eq!(ok.wayland_requests[0].id, 513);
        assert_eq!(ok.wayland_requests[0].title, "Native Wayland");
        assert_eq!(ok.wayland_requests[1].action, WindowControlAction::Close);
        assert_eq!(ok.wayland_requests[1].title, "Other Window");
        assert!(!ok.execute, "dry run by default");
        // --display is carried through when given.
        let ok = parse_window_control_args(
            &[
                "--apply".into(),
                "wayland".into(),
                "--display".into(),
                "wayland-1".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
                "--execute".into(),
            ],
            None,
        )
        .unwrap();
        assert_eq!(ok.display.as_deref(), Some("wayland-1"));
        assert!(ok.execute);
        for bad in [
            // Wayland request without its --title.
            vec![
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:1".into(),
            ],
            // Second request missing its title.
            vec![
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
                "--request".into(),
                "close:2".into(),
            ],
            // --title not immediately after its --request.
            vec![
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:1".into(),
                "--execute".into(),
                "--title".into(),
                "T".into(),
            ],
            vec![
                "--apply".into(),
                "wayland".into(),
                "--title".into(),
                "T".into(),
                "--request".into(),
                "focus:1".into(),
            ],
            // Doubled --title on one request.
            vec![
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
                "--title".into(),
                "U".into(),
            ],
            // x11 takes no --title.
            vec![
                "--apply".into(),
                "x11".into(),
                "--display".into(),
                ":0".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
            ],
            // Duplicate action+id refused (same id with the
            // other action is fine, checked below).
            vec![
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
            ],
            // Empty / control-character titles.
            vec![
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "".into(),
            ],
            vec![
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "bad\ttitle".into(),
            ],
            // Bad id, same canonical rules as x11.
            vec![
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:0123".into(),
                "--title".into(),
                "T".into(),
            ],
            vec![
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:0".into(),
                "--title".into(),
                "T".into(),
            ],
        ] {
            assert!(
                parse_window_control_args(&bad, None).is_err(),
                "must refuse {bad:?}"
            );
        }
        // Same id, different action: not a duplicate.
        assert!(parse_window_control_args(
            &[
                "--apply".into(),
                "wayland".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
                "--request".into(),
                "close:1".into(),
                "--title".into(),
                "T".into(),
            ],
            None,
        )
        .is_ok());
        // Over the request cap.
        let mut args = vec!["--apply".into(), "wayland".into()];
        for n in 0..=MAX_WINDOW_CONTROL_REQUESTS {
            args.push("--request".into());
            args.push(format!("focus:{}", n + 1));
            args.push("--title".into());
            args.push("T".into());
        }
        assert!(parse_window_control_args(&args, None).is_err());
    }

    #[test]
    fn window_control_hyprland_args_parse_and_refuse() {
        // Title pairing mirrors wayland; --hyprctl-bin is
        // carried through, display stays None.
        let ok = parse_window_control_args(
            &[
                "--apply".into(),
                "hyprland".into(),
                "--hyprctl-bin".into(),
                "/usr/bin/hyprctl".into(),
                "--request".into(),
                "focus:513".into(),
                "--title".into(),
                "Editor".into(),
                "--request".into(),
                "close:514".into(),
                "--title".into(),
                "Terminal".into(),
                "--execute".into(),
            ],
            None,
        )
        .unwrap();
        assert_eq!(ok.display, None);
        assert!(ok.requests.is_empty() && ok.wayland_requests.is_empty());
        assert_eq!(ok.hyprctl_bin, Some(PathBuf::from("/usr/bin/hyprctl")));
        assert_eq!(ok.hyprland_requests.len(), 2);
        assert_eq!(ok.hyprland_requests[0].action, WindowControlAction::Focus);
        assert_eq!(ok.hyprland_requests[0].id, 513);
        assert_eq!(ok.hyprland_requests[0].title, "Editor");
        assert_eq!(ok.hyprland_requests[1].action, WindowControlAction::Close);
        assert!(ok.execute);
        // No --hyprctl-bin: None, so the apply uses $PATH.
        let ok = parse_window_control_args(
            &[
                "--apply".into(),
                "hyprland".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
            ],
            None,
        )
        .unwrap();
        assert_eq!(ok.hyprctl_bin, None);
        assert!(!ok.execute, "dry run by default");
        for bad in [
            // Request without its --title.
            vec![
                "--apply".into(),
                "hyprland".into(),
                "--request".into(),
                "focus:1".into(),
            ],
            // --title not immediately after its --request.
            vec![
                "--apply".into(),
                "hyprland".into(),
                "--request".into(),
                "focus:1".into(),
                "--execute".into(),
                "--title".into(),
                "T".into(),
            ],
            // Duplicate action+id refused.
            vec![
                "--apply".into(),
                "hyprland".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
            ],
            // --display does not apply to hyprland.
            vec![
                "--apply".into(),
                "hyprland".into(),
                "--display".into(),
                "wayland-1".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
            ],
            // --hyprctl-bin only applies to hyprland.
            vec![
                "--apply".into(),
                "x11".into(),
                "--display".into(),
                ":0".into(),
                "--hyprctl-bin".into(),
                "/usr/bin/hyprctl".into(),
                "--request".into(),
                "focus:1".into(),
            ],
            vec![
                "--apply".into(),
                "wayland".into(),
                "--hyprctl-bin".into(),
                "/usr/bin/hyprctl".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
            ],
            // Repeated / empty --hyprctl-bin.
            vec![
                "--apply".into(),
                "hyprland".into(),
                "--hyprctl-bin".into(),
                "/usr/bin/hyprctl".into(),
                "--hyprctl-bin".into(),
                "/opt/hyprctl".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
            ],
            vec![
                "--apply".into(),
                "hyprland".into(),
                "--hyprctl-bin".into(),
                "".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "T".into(),
            ],
            // Empty / control-character titles, bad ids:
            // same canonical rules as wayland.
            vec![
                "--apply".into(),
                "hyprland".into(),
                "--request".into(),
                "focus:1".into(),
                "--title".into(),
                "".into(),
            ],
            vec![
                "--apply".into(),
                "hyprland".into(),
                "--request".into(),
                "focus:0".into(),
                "--title".into(),
                "T".into(),
            ],
        ] {
            assert!(
                parse_window_control_args(&bad, None).is_err(),
                "must refuse {bad:?}"
            );
        }
        // Dry run spawns nothing (the binary need not even
        // exist); --execute against a missing binary is rc1,
        // not a usage error.
        let plan = run_window_control(&[
            "--apply".into(),
            "hyprland".into(),
            "--hyprctl-bin".into(),
            "/nonexistent/hyprctl".into(),
            "--request".into(),
            "focus:1".into(),
            "--title".into(),
            "No Such Window".into(),
        ]);
        assert_eq!(plan, ExitCode::SUCCESS);
        let failed = run_window_control(&[
            "--apply".into(),
            "hyprland".into(),
            "--hyprctl-bin".into(),
            "/nonexistent/hyprctl".into(),
            "--request".into(),
            "focus:1".into(),
            "--title".into(),
            "No Such Window".into(),
            "--execute".into(),
        ]);
        assert_eq!(failed, ExitCode::from(1));
    }
}
