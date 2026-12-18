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
use std::path::PathBuf;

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
            if s.contains(',') || s.chars().any(|c| c.is_control()) {
                errors.push(format!(
                    "SPICE unix socket path {s:?} contains a comma or control character"
                ));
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
    let mut spice = format!(
        "-spice {listen_fragment},disable-ticketing=off,image-compression={}",
        req.image_compression
    );
    if let (SpiceListen::LoopbackTcp { .. }, Some(ticket)) = (&req.listen, &req.ticket) {
        spice.push_str(&format!(",password={ticket}"));
    }
    if !req.clipboard.enabled {
        // SPICE has no per-direction clipboard switch; the vdagent
        // channel carries it. Disabling is expressed by omitting
        // the channel below, and said out loud here.
        warnings.push(
            "clipboard disabled: vdagent channel omitted, so dynamic resolution and \
             file drag-and-drop are also unavailable"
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
    if req.vdagent && req.clipboard.enabled {
        fragments.push("-chardev spicevmc,id=vdagent,name=vdagent".into());
        fragments.push("-device virtserialport,chardev=vdagent,name=com.redhat.spice.0".into());
        steps.push(format!(
            "Clipboard sync {} capped at {} bytes by policy; SPICE itself has no \
             per-direction switch, so direction limits are enforced by the host client",
            match (req.clipboard.host_to_guest, req.clipboard.guest_to_host) {
                (true, true) => "both directions",
                (true, false) => "host-to-guest only",
                (false, true) => "guest-to-host only",
                (false, false) => "neither direction (channel present for resolution only)",
            },
            req.clipboard.max_bytes
        ));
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
    fn clipboard_disabled_omits_channel_and_says_so() {
        let mut req = tcp_req();
        req.clipboard.enabled = false;
        let plan = plan_spice(&req).unwrap();
        assert_eq!(plan.qemu_fragments.len(), 2);
        assert!(plan.warnings.iter().any(|w| w.contains("omitted")));
    }
}
