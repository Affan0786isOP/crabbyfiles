//! SPICE display-channel planning for seamless VMs: the QEMU
//! `-spice` server fragment, the vdagent virtserialport channel
//! (clipboard, dynamic resolution, file drag-and-drop), and the
//! display device choice — as a dry-run plan.
//!
//! Honest scope: seamless windows/clipboard/drag-and-drop need
//! SPICE guest tools inside the guest (Windows: spice-guest-tools;
//! Linux: spice-vdagent). This module validates a requested SPICE
//! setup and emits the QEMU fragments and guest-side steps as
//! data. It does not spawn QEMU, open a socket, or install guest
//! tools; no real SPICE session is verified. The server is
//! loopback-only or a unix socket by construction — a SPICE
//! server reachable from the LAN would hand the guest console to
//! the network, so non-loopback binds are refused, and ticket
//! auth is required for TCP.

use crate::vm::{ClipboardPolicy, GuestOs};
use std::io::Read;
use std::path::{Path, PathBuf};

/// How the SPICE server listens. There is deliberately no
/// non-loopback TCP variant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpiceListen {
    /// `addr=127.0.0.1,port=N` plus ticket auth.
    LoopbackTcp { port: u16 },
    /// `unix=on,addr=<path>`; filesystem permissions are the
    /// access control, so no ticket is emitted.
    UnixSocket { path: PathBuf },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpiceDisplay {
    /// QXL: the classic SPICE display device, best guest-driver
    /// support on Windows.
    Qxl,
    /// virtio-gpu: better on Linux guests, needs virgl for 3D.
    VirtioGpu,
}

#[derive(Clone, Debug)]
pub struct SpiceRequest {
    pub guest: GuestOs,
    pub listen: SpiceListen,
    pub display: SpiceDisplay,
    /// vdagent channel: clipboard sync, dynamic resolution,
    /// file drag-and-drop. Without it SPICE is display+input only.
    pub vdagent: bool,
    pub clipboard: ClipboardPolicy,
    /// Image compression: `auto_glz` (default), `auto_lz`, `quic`,
    /// `glz`, `lz`, `off`. Validated against the QEMU allowlist.
    pub image_compression: String,
    /// Ticket password for TCP. `None` with TCP is refused:
    /// loopback is not authentication (any local process could
    /// connect to the guest console).
    pub ticket: Option<String>,
}

impl Default for SpiceRequest {
    fn default() -> Self {
        Self {
            guest: GuestOs::Windows,
            listen: SpiceListen::LoopbackTcp { port: 5900 },
            display: SpiceDisplay::Qxl,
            vdagent: true,
            clipboard: ClipboardPolicy {
                enabled: true,
                host_to_guest: true,
                guest_to_host: true,
                max_bytes: 1024 * 1024,
            },
            image_compression: "auto_glz".into(),
            ticket: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpicePlan {
    /// QEMU argv fragments, in order: display device, `-spice`,
    /// and (with vdagent) the chardev + virtserialport pair.
    pub qemu_fragments: Vec<String>,
    pub steps: Vec<String>,
    pub warnings: Vec<String>,
}

const COMPRESSIONS: [&str; 6] = ["auto_glz", "auto_lz", "quic", "glz", "lz", "off"];

fn shell_safe(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=@+".contains(c))
}

/// Validate a SPICE request and emit the dry-run plan. Errors are
/// collected, not first-only, so a caller can fix everything in
/// one pass.
pub fn plan_spice(req: &SpiceRequest) -> Result<SpicePlan, Vec<String>> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    if !COMPRESSIONS.contains(&req.image_compression.as_str()) {
        errors.push(format!(
            "image compression {:?} is not one of {}",
            req.image_compression,
            COMPRESSIONS.join("/")
        ));
    }

    let listen_fragment = match &req.listen {
        SpiceListen::LoopbackTcp { port } => {
            if *port < 1024 {
                errors.push(format!(
                    "SPICE port {port} is privileged; use an unprivileged port (>= 1024)"
                ));
            }
            match &req.ticket {
                None => errors.push(
                    "TCP SPICE requires a ticket password: loopback alone lets any local \
                     process connect to the guest console"
                        .into(),
                ),
                Some(t) if t.len() < 8 => {
                    errors.push("SPICE ticket must be at least 8 characters".into())
                }
                Some(t) if !shell_safe(t) => errors.push(
                    "SPICE ticket contains characters that cannot ride in a QEMU argv fragment"
                        .into(),
                ),
                Some(_) => {}
            }
            format!("port={port},addr=127.0.0.1")
        }
        SpiceListen::UnixSocket { path } => {
            let s = path.to_string_lossy();
            if !path.is_absolute() {
                errors.push(format!("SPICE unix socket path {s} must be absolute"));
            }
            if s.contains(',') || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
                errors.push(format!(
                    "SPICE unix socket path {s:?} contains a comma, whitespace, or control \
                     character (the fragment must stay shell-unambiguous)"
                ));
            }
            // sun_path is 108 bytes including the NUL terminator.
            if s.len() > 107 {
                errors.push(format!(
                    "SPICE unix socket path is {} bytes; sun_path allows at most 107",
                    s.len()
                ));
            }
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() && !parent.exists() {
                    warnings.push(format!(
                        "SPICE unix socket parent {} does not exist yet; QEMU will fail to \
                         bind until it is created",
                        parent.display()
                    ));
                }
            }
            if path.exists() {
                warnings.push(
                    "a file already exists at the SPICE socket path; QEMU may refuse to \
                     bind over a stale socket"
                        .into(),
                );
            }
            if req.ticket.is_some() {
                warnings.push(
                    "ticket is ignored for unix-socket SPICE; socket file permissions are \
                     the access control"
                        .into(),
                );
            }
            format!("unix=on,addr={s}")
        }
    };

    if req.clipboard.enabled && !req.vdagent {
        errors.push(
            "shared clipboard needs the vdagent channel; enable vdagent or disable clipboard"
                .into(),
        );
    }
    if req.clipboard.enabled && req.clipboard.max_bytes == 0 {
        errors.push("clipboard byte cap must be nonzero when clipboard is enabled".into());
    }
    if matches!(req.guest, GuestOs::Linux) && matches!(req.display, SpiceDisplay::Qxl) {
        warnings.push(
            "QXL on a Linux guest works but virtio-gpu is the better-supported display; \
             consider --display virtio-gpu"
                .into(),
        );
    }
    if matches!(req.guest, GuestOs::Windows) && matches!(req.display, SpiceDisplay::VirtioGpu) {
        warnings.push(
            "virtio-gpu on a Windows guest needs the virtio-win drivers installed first; \
             QXL works with the SPICE guest tools alone"
                .into(),
        );
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let display_fragment = match req.display {
        SpiceDisplay::Qxl => "-device qxl-vga,vgamem_mb=64".to_string(),
        SpiceDisplay::VirtioGpu => "-device virtio-gpu-pci".to_string(),
    };
    // Unix mode relies on socket file permissions, so ticketing is
    // disabled outright rather than left on with no password set
    // (whether QEMU would accept clients in that combination is
    // unverified — no QEMU on the build VM; the executor slice
    // must confirm against a real QEMU).
    let ticketing = match req.listen {
        SpiceListen::LoopbackTcp { .. } => "off",
        SpiceListen::UnixSocket { .. } => "on",
    };
    let mut spice = format!(
        "-spice {listen_fragment},disable-ticketing={ticketing},image-compression={}",
        req.image_compression
    );
    if let (SpiceListen::LoopbackTcp { .. }, Some(ticket)) = (&req.listen, &req.ticket) {
        spice.push_str(&format!(",password={ticket}"));
        warnings.push(
            "the -spice fragment is secret-bearing (it carries the ticket): do not log \
             or share the printed plan, and prefer setting the password via the QEMU \
             monitor at spawn time — QEMU argv is world-readable via /proc"
                .into(),
        );
    }
    if !req.clipboard.enabled && req.vdagent {
        // SPICE has no clipboard switch on the vdagent channel;
        // keep the channel for dynamic resolution/drag-and-drop
        // and disable clipboard at the client/policy layer.
        warnings.push(
            "clipboard disabled by policy: vdagent channel kept for dynamic resolution \
             and file drag-and-drop, so clipboard must be disabled in the SPICE client \
             (the channel itself cannot switch it off)"
                .into(),
        );
    }

    let mut fragments = vec![display_fragment, spice];
    let mut steps = vec![match req.guest {
        GuestOs::Windows => {
            "Install spice-guest-tools inside the Windows guest (vdagent + QXL driver)".into()
        }
        GuestOs::Linux => {
            "Install spice-vdagent inside the Linux guest and enable its service".into()
        }
    }];
    if req.vdagent {
        fragments.push("-chardev spicevmc,id=vdagent,name=vdagent".into());
        fragments.push("-device virtserialport,chardev=vdagent,name=com.redhat.spice.0".into());
        steps.push(if req.clipboard.enabled {
            format!(
                "Clipboard sync {} capped at {} bytes by policy; SPICE itself has no \
             per-direction switch, so direction limits are enforced by the host client",
                match (req.clipboard.host_to_guest, req.clipboard.guest_to_host) {
                    (true, true) => "both directions",
                    (true, false) => "host-to-guest only",
                    (false, true) => "guest-to-host only",
                    (false, false) => "neither direction (channel present for resolution only)",
                },
                req.clipboard.max_bytes
            )
        } else {
            "Clipboard disabled by policy; vdagent channel present for dynamic \
             resolution and file drag-and-drop only"
                .into()
        });
    }
    steps.push(
        "Connect a SPICE client (remote-viewer) to the planned endpoint; nothing was \
         spawned by this plan"
            .into(),
    );

    Ok(SpicePlan {
        qemu_fragments: fragments,
        steps,
        warnings,
    })
}

/// Read a SPICE ticket from a file so it never rides in argv
/// (visible in `ps` and shell history). Capped at 4 KiB; one
/// trailing newline (LF or CRLF) is trimmed. Errors never echo
/// the file contents.
pub fn read_ticket_file(path: &Path) -> Result<String, String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat ticket file {}: {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "ticket file {} must be a regular file, not a symlink or special file",
            path.display()
        ));
    }
    let mut buf = Vec::new();
    open_no_follow(path)
        .and_then(|f| f.take(4097).read_to_end(&mut buf))
        .map_err(|e| format!("cannot read ticket file {}: {e}", path.display()))?;
    if buf.len() > 4096 {
        return Err(format!(
            "ticket file {} is over the 4 KiB cap",
            path.display()
        ));
    }
    let text = String::from_utf8(buf)
        .map_err(|_| format!("ticket file {} is not valid UTF-8", path.display()))?;
    let ticket = text.strip_suffix('\n').unwrap_or(&text);
    let ticket = ticket.strip_suffix('\r').unwrap_or(ticket);
    if ticket.is_empty() {
        return Err(format!("ticket file {} is empty", path.display()));
    }
    if ticket.chars().any(|c| c.is_control()) {
        return Err(format!(
            "ticket file {} contains control characters (one line only)",
            path.display()
        ));
    }
    Ok(ticket.to_string())
}

/// Open without following a final symlink, closing the
/// stat-then-open swap window (Remy, #400). O_NOFOLLOW values:
/// Linux 0o400000, macOS/BSD 0x0100; other platforms fall back
/// to the symlink_metadata check above.
fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "linux")]
        const FLAGS: i32 = 0o400000 | 0o4000; // O_NOFOLLOW | O_NONBLOCK
        #[cfg(not(target_os = "linux"))]
        const FLAGS: i32 = 0x0100 | 0x0004; // O_NOFOLLOW | O_NONBLOCK
        opts.custom_flags(FLAGS);
    }
    let file = opts.open(path)?;
    // The opened object itself must be a regular file.
    // O_NONBLOCK keeps a FIFO swapped in after the stat from
    // blocking the open itself; O_NOFOLLOW refuses a
    // swapped-in symlink.
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "ticket file is not a regular file",
        ));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tcp_req() -> SpiceRequest {
        SpiceRequest {
            ticket: Some("correct-horse".into()),
            ..SpiceRequest::default()
        }
    }

    #[test]
    fn loopback_tcp_plan_has_display_spice_and_vdagent() {
        let plan = plan_spice(&tcp_req()).unwrap();
        assert_eq!(plan.qemu_fragments.len(), 4);
        assert!(plan.qemu_fragments[0].contains("qxl-vga"));
        assert!(plan.qemu_fragments[1].contains("addr=127.0.0.1"));
        assert!(plan.qemu_fragments[1].contains("password=correct-horse"));
        assert!(plan.qemu_fragments[3].contains("com.redhat.spice.0"));
        assert!(plan.steps.iter().any(|s| s.contains("spice-guest-tools")));
    }

    #[test]
    fn tcp_without_ticket_is_refused() {
        let err = plan_spice(&SpiceRequest::default()).unwrap_err();
        assert!(err.iter().any(|e| e.contains("ticket")), "{err:?}");
    }

    #[test]
    fn unix_socket_needs_no_ticket_and_warns_if_given() {
        let req = SpiceRequest {
            listen: SpiceListen::UnixSocket {
                path: PathBuf::from("/run/user/1000/crabby-spice.sock"),
            },
            ticket: Some("correct-horse".into()),
            ..SpiceRequest::default()
        };
        let plan = plan_spice(&req).unwrap();
        assert!(plan.qemu_fragments[1].contains("unix=on"));
        assert!(!plan.qemu_fragments[1].contains("password="));
        assert!(plan.warnings.iter().any(|w| w.contains("ignored")));
    }

    #[test]
    fn clipboard_without_vdagent_and_bad_compression_refused_together() {
        let req = SpiceRequest {
            vdagent: false,
            image_compression: "zip".into(),
            ..tcp_req()
        };
        let err = plan_spice(&req).unwrap_err();
        assert_eq!(err.len(), 2, "{err:?}");
    }

    #[test]
    fn privileged_port_and_relative_socket_refused() {
        let req = SpiceRequest {
            listen: SpiceListen::LoopbackTcp { port: 590 },
            ..tcp_req()
        };
        assert!(plan_spice(&req).unwrap_err()[0].contains("privileged"));
        let req = SpiceRequest {
            listen: SpiceListen::UnixSocket {
                path: PathBuf::from("relative.sock"),
            },
            ..SpiceRequest::default()
        };
        assert!(plan_spice(&req).unwrap_err()[0].contains("absolute"));
    }

    #[test]
    fn clipboard_disabled_keeps_channel_and_says_so() {
        let mut req = tcp_req();
        req.clipboard.enabled = false;
        let plan = plan_spice(&req).unwrap();
        // Channel kept for dynamic resolution/drag-and-drop.
        assert_eq!(plan.qemu_fragments.len(), 4);
        assert!(plan.warnings.iter().any(|w| w.contains("client")));
        assert!(plan.steps.iter().any(|s| s.contains("disabled by policy")));
    }

    #[test]
    fn review_notes_socket_and_ticket_hardening() {
        // TCP plan warns the fragment is secret-bearing.
        let plan = plan_spice(&tcp_req()).unwrap();
        assert!(plan.warnings.iter().any(|w| w.contains("secret-bearing")));
        assert!(plan.qemu_fragments[1].contains("disable-ticketing=off"));
        // Unix mode disables ticketing (socket perms are the gate).
        let req = SpiceRequest {
            listen: SpiceListen::UnixSocket {
                path: PathBuf::from("/tmp/crabby-spice.sock"),
            },
            ..SpiceRequest::default()
        };
        let plan = plan_spice(&req).unwrap();
        assert!(plan.qemu_fragments[1].contains("disable-ticketing=on"));
        // Whitespace and over-long sun_path refused.
        for bad in [
            "/tmp/has space.sock".to_string(),
            format!("/{}.sock", "a".repeat(120)),
        ] {
            let req = SpiceRequest {
                listen: SpiceListen::UnixSocket {
                    path: PathBuf::from(bad),
                },
                ..SpiceRequest::default()
            };
            assert!(plan_spice(&req).is_err());
        }
    }
    #[test]
    fn ticket_file_read_trims_newline_and_refuses_hostile() {
        let dir = std::env::temp_dir().join(format!("crabby-spice-ticket-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("ticket");
        std::fs::write(&good, "correct-horse\n").unwrap();
        assert_eq!(read_ticket_file(&good).unwrap(), "correct-horse");
        std::fs::write(&good, "correct-horse\r\n").unwrap();
        assert_eq!(read_ticket_file(&good).unwrap(), "correct-horse");
        std::fs::write(&good, "two\nlines\n").unwrap();
        assert!(read_ticket_file(&good).unwrap_err().contains("control"));
        std::fs::write(&good, "").unwrap();
        assert!(read_ticket_file(&good).unwrap_err().contains("empty"));
        std::fs::write(&good, "x".repeat(4097)).unwrap();
        assert!(read_ticket_file(&good).unwrap_err().contains("cap"));
        assert!(read_ticket_file(&dir.join("missing")).is_err());
        assert!(read_ticket_file(&dir).unwrap_err().contains("regular file"));
        #[cfg(unix)]
        {
            let link = dir.join("link");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(&good, &link).unwrap();
            assert!(read_ticket_file(&link)
                .unwrap_err()
                .contains("regular file"));
            // A fifo swapped in after the stat must refuse at
            // open, not block: exercise open_no_follow directly.
            let fifo = dir.join("pipe");
            assert!(std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success());
            assert!(open_no_follow(&fifo).is_err());
            assert!(read_ticket_file(&fifo)
                .unwrap_err()
                .contains("regular file"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
