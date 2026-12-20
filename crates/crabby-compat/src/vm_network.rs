//! VM network-mode planning: the QEMU argv fragment for each
//! [`NetworkMode`], plus an honest statement of what that mode
//! exposes and what it does not provide.
//!
//! Honest scope: this is a dry-run plan. Nothing here spawns
//! QEMU, binds a socket, configures a bridge, or sets up guest
//! networking. In particular the host-only mode is only a QEMU
//! socket netdev listening on loopback — it is not a managed
//! host-only network with DHCP, NAT, or a recorded rendezvous
//! port, and the notes say so rather than implying otherwise.

use crate::vm::NetworkMode;

/// The network fragment of a VM plan: the stable mode word the
/// CLI/registry use, the exact QEMU argv for the mode, a short
/// exposure classification, and honest notes about limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkPlan {
    /// Stable word for the mode: `"nat"`, `"host-only"`, or
    /// `"off"`.
    pub mode_word: &'static str,
    /// Exact QEMU argv fragment for the mode, in order.
    pub argv: Vec<String>,
    /// Exposure classification: `"outbound-only"`,
    /// `"loopback-listener"`, or `"none"`.
    pub exposure: &'static str,
    /// Honest limits of the mode — what it does not provide.
    pub notes: Vec<&'static str>,
}

/// Plan the QEMU network fragment for `mode`. This mirrors the
/// network match in [`crate::vm::build_vm_plan`]; the two must
/// agree on argv, and the tests here pin the exact strings.
pub fn network_plan(mode: NetworkMode) -> NetworkPlan {
    match mode {
        NetworkMode::Nat => NetworkPlan {
            mode_word: "nat",
            argv: vec![
                "-netdev".into(),
                "user,id=net0".into(),
                "-device".into(),
                "virtio-net-pci,netdev=net0".into(),
            ],
            exposure: "outbound-only",
            notes: vec![
                "QEMU user-mode NAT: the guest can make outbound \
                 connections through the host, but no inbound \
                 listener is opened",
                "no hostfwd rules are configured, so nothing on \
                 the host or LAN can initiate a connection into \
                 the guest through this plan",
            ],
        },
        NetworkMode::HostOnly => NetworkPlan {
            mode_word: "host-only",
            argv: vec![
                "-netdev".into(),
                // Loopback only: a bare "listen=:0" would bind
                // every host interface, exposing the guest's
                // raw Ethernet segment to the LAN.
                "socket,id=net0,listen=127.0.0.1:0".into(),
                "-device".into(),
                "virtio-net-pci,netdev=net0".into(),
            ],
            exposure: "loopback-listener",
            notes: vec![
                "QEMU opens a TCP listener on 127.0.0.1 only; \
                 the ephemeral port is chosen by QEMU at start \
                 and is not recorded in the spec, so peer VMs \
                 cannot be pointed at it from the registry alone",
                "no DHCP or NAT is provided on this segment; \
                 the guest needs static network configuration",
                "the listener binds loopback only, so it is not \
                 reachable from the LAN, but any local process \
                 that finds the port could connect to the \
                 guest's Ethernet segment",
            ],
        },
        NetworkMode::Off => NetworkPlan {
            mode_word: "off",
            argv: vec!["-nic".into(), "none".into()],
            exposure: "none",
            notes: vec![
                "no network device is given to the guest, and \
                 -nic none also suppresses QEMU's default NIC",
            ],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nat_plan_is_exact() {
        let plan = network_plan(NetworkMode::Nat);
        assert_eq!(plan.mode_word, "nat");
        assert_eq!(
            plan.argv,
            vec![
                "-netdev".to_string(),
                "user,id=net0".to_string(),
                "-device".to_string(),
                "virtio-net-pci,netdev=net0".to_string(),
            ]
        );
        assert_eq!(plan.exposure, "outbound-only");
        assert!(!plan.notes.is_empty());
    }

    #[test]
    fn host_only_plan_is_exact_and_loopback_only() {
        let plan = network_plan(NetworkMode::HostOnly);
        assert_eq!(plan.mode_word, "host-only");
        assert_eq!(
            plan.argv,
            vec![
                "-netdev".to_string(),
                "socket,id=net0,listen=127.0.0.1:0".to_string(),
                "-device".to_string(),
                "virtio-net-pci,netdev=net0".to_string(),
            ]
        );
        assert_eq!(plan.exposure, "loopback-listener");
        assert!(!plan.notes.is_empty());
        // The listener must name loopback explicitly: a bare
        // "listen=:0" binds every host interface.
        assert!(plan.argv.iter().any(|arg| arg.contains("127.0.0.1")));
        assert!(!plan.argv.iter().any(|arg| arg.contains("listen=:0")));
    }

    #[test]
    fn off_plan_is_exact() {
        let plan = network_plan(NetworkMode::Off);
        assert_eq!(plan.mode_word, "off");
        assert_eq!(plan.argv, vec!["-nic".to_string(), "none".to_string()]);
        assert_eq!(plan.exposure, "none");
        assert!(!plan.notes.is_empty());
    }

    #[test]
    fn mode_words_and_exposures_are_distinct() {
        let plans = [
            network_plan(NetworkMode::Nat),
            network_plan(NetworkMode::HostOnly),
            network_plan(NetworkMode::Off),
        ];
        for (i, a) in plans.iter().enumerate() {
            for b in &plans[i + 1..] {
                assert_ne!(a.mode_word, b.mode_word);
                assert_ne!(a.exposure, b.exposure);
                assert_ne!(a.argv, b.argv);
            }
        }
    }
}
