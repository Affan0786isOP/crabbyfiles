//! `vm network` managed-network contract: a registered VM's
//! saved network mode is resolved to its QEMU netdev argv
//! fragments and exposure class. `plan` and `status` are
//! read-only; `status` reports the configured mode/exposure
//! and states that live netdev state is not observable from
//! the registry — no probe is faked, nothing is connected or
//! bound, and no QEMU is spawned.

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crabby-compat"))
        .args(args)
        .output()
        .expect("spawn crabby-compat")
}

fn code(out: &Output) -> i32 {
    out.status.code().expect("exit code")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

struct Fixture {
    dir: std::path::PathBuf,
    registry: String,
}

fn fixture(network: &str) -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-vm-network-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let disk = dir.join("disk.qcow2");
    std::fs::write(&disk, b"fixture").unwrap();
    let registry = dir.join("vms.txt");
    let out = run(&[
        "vm",
        "registry",
        "add",
        registry.to_str().unwrap(),
        "win",
        "--disk",
        disk.to_str().unwrap(),
        "--network",
        network,
    ]);
    assert_eq!(code(&out), 0, "registry add: {}", stderr(&out));
    Fixture {
        dir,
        registry: registry.to_str().unwrap().to_string(),
    }
}

#[test]
fn plan_and_status_resolve_each_mode() {
    // (mode, exposure, argv fragments that must appear)
    for (mode, exposure, fragments) in [
        (
            "nat",
            "outbound-only",
            &["-netdev", "user,id=net0", "virtio-net-pci,netdev=net0"][..],
        ),
        (
            "host-only",
            "loopback-listener",
            &[
                "-netdev",
                "socket,id=net0,listen=127.0.0.1:0",
                "virtio-net-pci,netdev=net0",
            ][..],
        ),
        ("off", "none", &["-nic", "none"][..]),
    ] {
        let fx = fixture(mode);
        let before = std::fs::read(&fx.registry).unwrap();
        for action in ["plan", "status"] {
            let out = run(&["vm", "network", &fx.registry, "win", action]);
            assert_eq!(code(&out), 0, "{mode} {action}: {}", stderr(&out));
            let text = stdout(&out);
            assert!(text.contains("vm: win"), "{mode} {action}: {text}");
            assert!(
                text.contains(&format!("network mode: {mode}")),
                "{mode} {action}: {text}"
            );
            assert!(
                text.contains(&format!("exposure: {exposure}")),
                "{mode} {action}: {text}"
            );
            for fragment in fragments {
                assert!(text.contains(fragment), "{mode} {action}: {text}");
            }
            if action == "status" {
                // Honest runtime line: configured state only,
                // live netdev state is not observable and no
                // probe is faked. `off` is a valid configured
                // state here, not an error (rc0 above).
                assert!(text.contains("not observable"), "{mode} status: {text}");
                assert!(text.contains("configured"), "{mode} status: {text}");
            }
        }
        // Read-only: the registry file is byte-identical after
        // both actions.
        assert_eq!(std::fs::read(&fx.registry).unwrap(), before);
        let _ = std::fs::remove_dir_all(&fx.dir);
    }
}

#[test]
fn host_only_binds_loopback_only() {
    let fx = fixture("host-only");
    for action in ["plan", "status"] {
        let out = run(&["vm", "network", &fx.registry, "win", action]);
        assert_eq!(code(&out), 0, "{action}: {}", stderr(&out));
        let text = stdout(&out);
        assert!(text.contains("127.0.0.1"), "{action}: {text}");
        // The pre-fix fragment listened on all interfaces.
        assert!(!text.contains("listen=:0"), "{action}: {text}");
    }
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn unknown_vm_and_missing_registry_refused() {
    let fx = fixture("nat");
    let out = run(&["vm", "network", &fx.registry, "nope", "plan"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("no VM named"), "{}", stderr(&out));
    assert!(stderr(&out).contains("vm registry add"), "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(&fx.dir);

    // Missing registry: refused with the remedy, never created.
    let dir =
        std::env::temp_dir().join(format!("crabby-vm-network-missing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let missing = dir.join("vms.txt");
    let _ = std::fs::remove_file(&missing);
    let missing = missing.to_str().unwrap().to_string();
    for action in ["plan", "status"] {
        let out = run(&["vm", "network", &missing, "win", action]);
        assert_eq!(code(&out), 1, "{action}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("vm registry add"),
            "{action}: {}",
            stderr(&out)
        );
        assert!(
            !std::path::Path::new(&missing).exists(),
            "{action}: missing registry must not be created"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn strict_args_refused_before_registry_read() {
    let fx = fixture("nat");
    for args in [
        // Bad action.
        vec!["vm", "network", &fx.registry, "win", "bogus"],
        vec!["vm", "network", &fx.registry, "win", "serve"],
        // Extra positional.
        vec!["vm", "network", &fx.registry, "win", "plan", "extra"],
        // Unknown flag, and a repeated flag.
        vec!["vm", "network", &fx.registry, "win", "plan", "--bogus"],
        vec![
            "vm",
            "network",
            &fx.registry,
            "win",
            "status",
            "--bogus",
            "--bogus",
        ],
        vec!["vm", "network", &fx.registry, "win", "plan", "--execute"],
        // Missing args.
        vec!["vm", "network", &fx.registry, "win"],
        vec!["vm", "network", &fx.registry],
        vec!["vm", "network"],
        // Flags where positionals belong.
        vec!["vm", "network", "--bogus", "win", "plan"],
        vec!["vm", "network", &fx.registry, "--bogus", "plan"],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
    }
    let _ = std::fs::remove_dir_all(&fx.dir);

    // Strict parsing happens before the registry is read: a
    // malformed invocation against a missing registry is a
    // usage error (rc2), not a registry refusal (rc1), and
    // still creates nothing.
    let missing = std::env::temp_dir()
        .join(format!(
            "crabby-vm-network-strict-{}-vms.txt",
            std::process::id()
        ))
        .to_str()
        .unwrap()
        .to_string();
    let _ = std::fs::remove_file(&missing);
    let out = run(&["vm", "network", &missing, "win", "bogus"]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(!std::path::Path::new(&missing).exists());
}
