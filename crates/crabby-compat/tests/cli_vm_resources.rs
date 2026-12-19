//! `vm resources` managed host-resource bridge contract:
//! a registered VM's saved vCPU/RAM/KVM spec is assessed
//! against a probed host snapshot (CPU count, meminfo
//! total/available, KVM device presence). `plan` always
//! reports (rc0 even when unfit); `status` exits 0 only
//! when the spec fits. Fixture meminfo/KVM paths are
//! injected with `--meminfo`/`--kvm-path`; the KVM path
//! is never opened and nothing is created or spawned —
//! no QEMU is involved.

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
    meminfo_big: String,
    meminfo_small: String,
    kvm_file: String,
}

/// Register one VM named `win` (1 vCPU, `ram_mib` MiB RAM,
/// plus `extra` registry flags) alongside fixture probe
/// inputs: a roomy meminfo (32 GiB total / 16 GiB
/// available), a tight one (2 GiB total / 1 GiB
/// available — less than the 8192 MiB spec the unfit
/// case registers separately), and a regular file
/// standing in for the KVM device (present but not a
/// character device).
fn fixture_ram(ram_mib: &str, extra: &[&str]) -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-vm-resources-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let disk = dir.join("disk.qcow2");
    std::fs::write(&disk, b"fixture").unwrap();
    let registry = dir.join("vms.txt");
    let mut args = vec![
        "vm",
        "registry",
        "add",
        registry.to_str().unwrap(),
        "win",
        "--disk",
        disk.to_str().unwrap(),
        "--vcpus",
        "1",
        "--ram-mib",
        ram_mib,
    ];
    args.extend_from_slice(extra);
    let out = run(&args);
    assert_eq!(code(&out), 0, "registry add: {}", stderr(&out));

    let meminfo_big = dir.join("meminfo-big");
    std::fs::write(
        &meminfo_big,
        "MemTotal:       33554432 kB\nMemFree:         8388608 kB\n\
         MemAvailable:   16777216 kB\n",
    )
    .unwrap();
    let meminfo_small = dir.join("meminfo-small");
    std::fs::write(
        &meminfo_small,
        "MemTotal:        2097152 kB\nMemFree:          524288 kB\n\
         MemAvailable:    1048576 kB\n",
    )
    .unwrap();
    let kvm_file = dir.join("kvm");
    std::fs::write(&kvm_file, b"not a device").unwrap();

    Fixture {
        dir,
        registry: registry.to_str().unwrap().to_string(),
        meminfo_big: meminfo_big.to_str().unwrap().to_string(),
        meminfo_small: meminfo_small.to_str().unwrap().to_string(),
        kvm_file: kvm_file.to_str().unwrap().to_string(),
    }
}

fn dir_listing(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn plan_reports_tcg_fallback_for_non_device_kvm() {
    // Default spec wants KVM; the fixture KVM path is a
    // regular file, so the plan must report the software
    // (tcg) fragments instead of accel=kvm — and still
    // exit 0, because plan is a report.
    let fx = fixture_ram("4096", &[]);
    let before = dir_listing(&fx.dir);
    let out = run(&[
        "vm",
        "resources",
        &fx.registry,
        "win",
        "plan",
        "--meminfo",
        &fx.meminfo_big,
        "--kvm-path",
        &fx.kvm_file,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("tcg"), "{text}");
    assert!(!text.contains("accel=kvm"), "{text}");
    // Read-only: fixtures untouched, nothing created.
    assert_eq!(
        std::fs::read(&fx.kvm_file).unwrap(),
        b"not a device",
        "kvm fixture must not be opened or written"
    );
    assert_eq!(dir_listing(&fx.dir), before);
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn status_fit_exits_zero() {
    // KVM Available needs a real character device, so the
    // fit case registers --no-kvm: 4096 MiB spec (the
    // Windows-guest minimum), roomy
    // meminfo, KVM state irrelevant.
    let fx = fixture_ram("4096", &["--no-kvm"]);
    let out = run(&[
        "vm",
        "resources",
        &fx.registry,
        "win",
        "status",
        "--kvm-path",
        &fx.kvm_file,
        "--meminfo",
        &fx.meminfo_big,
    ]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("verdict: fit"), "{text}");
    assert!(!text.contains("verdict: unfit"), "{text}");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn status_unfit_when_ram_exceeds_available() {
    // 8192 MiB spec against 1 GiB MemAvailable: unfit,
    // rc1 — but plan on the same inputs is still rc0 with
    // the problem shown inside the report.
    let fx = fixture_ram("8192", &["--no-kvm"]);
    let out = run(&[
        "vm",
        "resources",
        &fx.registry,
        "win",
        "status",
        "--meminfo",
        &fx.meminfo_small,
        "--kvm-path",
        &fx.kvm_file,
    ]);
    assert_eq!(code(&out), 1, "{}{}", stdout(&out), stderr(&out));
    assert!(stdout(&out).contains("verdict: unfit"), "{}", stdout(&out));

    let out = run(&[
        "vm",
        "resources",
        &fx.registry,
        "win",
        "plan",
        "--meminfo",
        &fx.meminfo_small,
        "--kvm-path",
        &fx.kvm_file,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn plan_with_default_probe_paths_reports() {
    // No injection flags: probes /proc/meminfo and
    // /dev/kvm (metadata only). Plan is a report, so rc0
    // whatever this host looks like.
    let fx = fixture_ram("4096", &["--no-kvm"]);
    let out = run(&["vm", "resources", &fx.registry, "win", "plan"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!stdout(&out).trim().is_empty(), "empty plan report");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn unknown_vm_and_missing_registry_refused() {
    let fx = fixture_ram("4096", &["--no-kvm"]);
    let out = run(&[
        "vm",
        "resources",
        &fx.registry,
        "nope",
        "status",
        "--meminfo",
        &fx.meminfo_big,
    ]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("no VM named"), "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(&fx.dir);

    // Valid arguments, missing registry: rc1 refused,
    // not usage.
    let missing = "/nonexistent-crabby-vm-resources-registry/vms.txt";
    let out = run(&["vm", "resources", missing, "win", "plan"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert!(stderr(&out).contains("refused:"), "{}", stderr(&out));
}

#[test]
fn strict_args_validated_before_registry_read() {
    // A nonexistent registry proves validation happens
    // first: reading it would be rc1, never rc2.
    let missing = "/nonexistent-crabby-vm-resources-registry/vms.txt";
    for args in [
        // Bad action.
        vec!["vm", "resources", missing, "win", "bogus"],
        vec!["vm", "resources", missing, "win", "serve"],
        // Flag before the action (action slot holds a flag).
        vec![
            "vm",
            "resources",
            missing,
            "win",
            "--meminfo",
            "m.txt",
            "plan",
        ],
        // Duplicate flags.
        vec![
            "vm",
            "resources",
            missing,
            "win",
            "plan",
            "--meminfo",
            "a.txt",
            "--meminfo",
            "b.txt",
        ],
        vec![
            "vm",
            "resources",
            missing,
            "win",
            "status",
            "--kvm-path",
            "a",
            "--kvm-path",
            "b",
        ],
        // Missing flag value.
        vec!["vm", "resources", missing, "win", "plan", "--meminfo"],
        vec!["vm", "resources", missing, "win", "status", "--kvm-path"],
        // Flag value that is itself a flag, or empty.
        vec![
            "vm",
            "resources",
            missing,
            "win",
            "plan",
            "--meminfo",
            "--kvm-path",
            "k",
        ],
        vec!["vm", "resources", missing, "win", "plan", "--meminfo", ""],
        // Unknown flag / extra positional.
        vec!["vm", "resources", missing, "win", "plan", "--bogus", "x"],
        vec!["vm", "resources", missing, "win", "plan", "extra"],
        vec![
            "vm",
            "resources",
            missing,
            "win",
            "plan",
            "--meminfo",
            "m.txt",
            "extra",
        ],
        // Registry/name in flag form, missing pieces.
        vec!["vm", "resources", "--meminfo", "win", "plan"],
        vec!["vm", "resources", missing, "--no-kvm", "plan"],
        vec!["vm", "resources", missing, "win"],
        vec!["vm", "resources", missing],
        vec!["vm", "resources"],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("usage:"), "{args:?}");
        assert!(
            stderr(&out).contains("vm resources <registry.txt> <name> plan|status"),
            "{args:?}: {}",
            stderr(&out)
        );
    }
}
