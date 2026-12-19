//! `vm vfio` managed passthrough bridge contract: a
//! registered VM is resolved to its saved VFIO devices;
//! plan/status are read-only, prepare/restore mirror raw
//! `vfio prepare|restore` state handling and dry-run unless
//! `--execute`, and a managed restore never rebinds a
//! device outside the spec. Fixture sysfs tree plus a fake
//! `modprobe` only — no host driver is unbound and no QEMU
//! is spawned.

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crabby-compat"))
        .args(args)
        .output()
        .expect("spawn crabby-compat")
}

fn run_with_path(args: &[&str], path: &std::path::Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crabby-compat"))
        .args(args)
        .env("PATH", path)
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
    sysfs: std::path::PathBuf,
    state: std::path::PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Registry with `win` (GPU + audio function, GPU primary)
/// and `plain` (no VFIO devices), plus an empty sysfs root
/// the caller plants devices into.
fn fixture() -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-vm-vfio-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let disk = dir.join("disk.qcow2");
    std::fs::write(&disk, b"fixture").unwrap();
    let registry = dir.join("vms.txt");
    let registry_arg = registry.to_str().unwrap().to_string();
    let disk_arg = disk.to_str().unwrap().to_string();
    let out = run(&[
        "vm",
        "registry",
        "add",
        &registry_arg,
        "win",
        "--disk",
        &disk_arg,
        "--vfio-device",
        "0000:01:00.0",
        "--vfio-device",
        "0000:01:00.1",
        "--vfio-primary",
        "0000:01:00.0",
    ]);
    assert_eq!(code(&out), 0, "registry add win: {}", stderr(&out));
    let out = run(&[
        "vm",
        "registry",
        "add",
        &registry_arg,
        "plain",
        "--disk",
        &disk_arg,
    ]);
    assert_eq!(code(&out), 0, "registry add plain: {}", stderr(&out));
    let sysfs = dir.join("sys");
    std::fs::create_dir_all(&sysfs).unwrap();
    Fixture {
        state: dir.join("vfio-state.txt"),
        dir,
        registry: registry_arg,
        sysfs,
    }
}

/// Plant both spec devices in IOMMU group 12 bound to the
/// given drivers, plus the `bus/pci` write targets the
/// executor needs (driver_override, driver/unbind, and the
/// vfio-pci/nvidia/snd_hda_intel bind files), all empty.
#[cfg(unix)]
fn plant(sysfs: &std::path::Path, gpu_driver: &str, audio_driver: &str) {
    for (addr, class, driver) in [
        ("0000:01:00.0", "0x030000\n", gpu_driver),
        ("0000:01:00.1", "0x040300\n", audio_driver),
    ] {
        let dev = sysfs.join(format!("kernel/iommu_groups/12/devices/{addr}"));
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(dev.join("vendor"), "0x10de\n").unwrap();
        std::fs::write(dev.join("device"), "0x2684\n").unwrap();
        std::fs::write(dev.join("class"), class).unwrap();
        std::fs::write(dev.join("boot_vga"), "0\n").unwrap();
        let target = sysfs.join(format!("bus/pci/drivers/{driver}"));
        std::fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, dev.join("driver")).unwrap();

        let bus = sysfs.join(format!("bus/pci/devices/{addr}"));
        std::fs::create_dir_all(bus.join("driver")).unwrap();
        std::fs::write(bus.join("driver_override"), "").unwrap();
        std::fs::write(bus.join("driver/unbind"), "").unwrap();
    }
    for driver in ["vfio-pci", "nvidia", "snd_hda_intel"] {
        let dir = sysfs.join(format!("bus/pci/drivers/{driver}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("bind"), "").unwrap();
    }
}

/// A `modprobe` that succeeds and does nothing, so executed
/// prepare runs its sysfs writes against the fixture only.
#[cfg(unix)]
fn fake_modprobe_bin(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let modprobe = bin.join("modprobe");
    std::fs::write(&modprobe, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&modprobe, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

#[cfg(unix)]
#[test]
fn plan_resolves_saved_devices_and_creates_nothing() {
    let fx = fixture();
    plant(&fx.sysfs, "nvidia", "snd_hda_intel");
    let sysfs_arg = fx.sysfs.to_str().unwrap();
    let registry_before = std::fs::read(&fx.registry).unwrap();

    let out = run(&[
        "vm",
        "vfio",
        &fx.registry,
        "win",
        "plan",
        "--sysfs-root",
        sysfs_arg,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("vm: win"), "{text}");
    assert!(
        text.contains("vfio-device: 0000:01:00.0 (primary GPU, x-vga=on)"),
        "{text}"
    );
    assert!(text.contains("vfio-device: 0000:01:00.1"), "{text}");
    assert!(
        text.contains("qemu args: -device vfio-pci,host=01:00.0,multifunction=on,x-vga=on"),
        "{text}"
    );
    assert!(text.contains("prepare: run: modprobe vfio-pci"), "{text}");
    assert!(
        text.contains("restore: write \"0000:01:00.0\" to /sys/bus/pci/drivers/nvidia/bind"),
        "{text}"
    );
    assert!(text.contains("warning:"), "{text}");
    assert!(
        text.contains(
            "equivalent raw command: crabby-compat vfio plan 0000:01:00.0 0000:01:00.1 \
             --primary 0000:01:00.0 --sysfs-root"
        ),
        "{text}"
    );
    assert!(text.contains("prepare must run before vm-run"), "{text}");
    assert!(text.contains("dry run"), "{text}");
    // Read-only: registry untouched, no state, no sysfs write.
    assert_eq!(std::fs::read(&fx.registry).unwrap(), registry_before);
    assert!(!fx.state.exists());
    let override_path = fx
        .sysfs
        .join("bus/pci/devices/0000:01:00.0/driver_override");
    assert_eq!(std::fs::read_to_string(override_path).unwrap(), "");

    // A romfile for a spec device joins the plan; one for a
    // foreign device is refused rc1 naming the address.
    let rom = fx.dir.join("gpu.rom");
    std::fs::write(&rom, b"rom").unwrap();
    let rom_arg = format!("0000:01:00.0={}", rom.display());
    let out = run(&[
        "vm",
        "vfio",
        &fx.registry,
        "win",
        "plan",
        "--sysfs-root",
        sysfs_arg,
        "--romfile",
        &rom_arg,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(
        stdout(&out).contains(&format!(",romfile={}", rom.display())),
        "{}",
        stdout(&out)
    );
    let out = run(&[
        "vm",
        "vfio",
        &fx.registry,
        "win",
        "plan",
        "--sysfs-root",
        sysfs_arg,
        "--romfile",
        "0000:02:00.0=/opt/gpu.rom",
    ]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("0000:02:00.0"), "{}", stderr(&out));

    // Devices absent from sysfs: every plan error printed,
    // rc1, still nothing created.
    let empty = fx.dir.join("empty-sys");
    std::fs::create_dir_all(&empty).unwrap();
    let out = run(&[
        "vm",
        "vfio",
        &fx.registry,
        "win",
        "plan",
        "--sysfs-root",
        empty.to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 1);
    assert!(
        stderr(&out).contains("in no IOMMU group"),
        "{}",
        stderr(&out)
    );
    assert!(!fx.state.exists());
}

#[test]
fn no_vfio_spec_refused_with_remedy_for_every_action() {
    let fx = fixture();
    let state_arg = fx.state.to_str().unwrap();
    for args in [
        vec!["vm", "vfio", &fx.registry, "plain", "plan"],
        vec!["vm", "vfio", &fx.registry, "plain", "status"],
        vec![
            "vm",
            "vfio",
            &fx.registry,
            "plain",
            "prepare",
            "--state",
            state_arg,
        ],
        vec![
            "vm",
            "vfio",
            &fx.registry,
            "plain",
            "restore",
            "--state",
            state_arg,
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 1, "{args:?}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("re-register") && stderr(&out).contains("--vfio-device"),
            "{args:?}: {}",
            stderr(&out)
        );
    }
    assert!(!fx.state.exists(), "refusals must not write state");
    // Unknown VM is rc1 too.
    let out = run(&["vm", "vfio", &fx.registry, "nope", "plan"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("no VM named"), "{}", stderr(&out));
}

#[cfg(unix)]
#[test]
fn status_ready_rc0_host_driver_rc1() {
    let fx = fixture();
    plant(&fx.sysfs, "vfio-pci", "vfio-pci");
    let sysfs_arg = fx.sysfs.to_str().unwrap();
    let out = run(&[
        "vm",
        "vfio",
        &fx.registry,
        "win",
        "status",
        "--sysfs-root",
        sysfs_arg,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("0000:01:00.0"), "{text}");
    assert!(text.contains("state=ready"), "{text}");
    assert!(text.contains("ready=2/2"), "{text}");

    // Already all on vfio-pci: executed prepare is a no-op
    // and writes no state record, mirroring raw vfio.
    let state_arg = fx.state.to_str().unwrap();
    let out = run(&[
        "vm",
        "vfio",
        &fx.registry,
        "win",
        "prepare",
        "--sysfs-root",
        sysfs_arg,
        "--state",
        state_arg,
        "--execute",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(
        stdout(&out).contains("nothing to prepare"),
        "{}",
        stdout(&out)
    );
    assert!(!fx.state.exists(), "no-op prepare writes no state");

    // Rebind the GPU to its host driver: not ready, rc1.
    let link = fx
        .sysfs
        .join("kernel/iommu_groups/12/devices/0000:01:00.0/driver");
    std::fs::remove_file(&link).unwrap();
    let target = fx.sysfs.join("bus/pci/drivers/nvidia");
    std::fs::create_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let out = run(&[
        "vm",
        "vfio",
        &fx.registry,
        "win",
        "status",
        "--sysfs-root",
        sysfs_arg,
    ]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("driver=nvidia"), "{text}");
    assert!(text.contains("state=host-driver"), "{text}");
    assert!(text.contains("ready=1/2"), "{text}");
}

#[cfg(unix)]
#[test]
fn prepare_dry_run_writes_nothing_then_execute_and_restore() {
    let fx = fixture();
    plant(&fx.sysfs, "nvidia", "snd_hda_intel");
    let sysfs_arg = fx.sysfs.to_str().unwrap();
    let state_arg = fx.state.to_str().unwrap();
    let override_path = fx
        .sysfs
        .join("bus/pci/devices/0000:01:00.0/driver_override");

    // Dry run: steps + would-be state named, nothing written.
    let out = run(&[
        "vm",
        "vfio",
        &fx.registry,
        "win",
        "prepare",
        "--sysfs-root",
        sysfs_arg,
        "--state",
        state_arg,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("prepare: run: modprobe vfio-pci"), "{text}");
    assert!(
        text.contains(&format!("would record 2 device(s) in {state_arg}")),
        "{text}"
    );
    assert!(text.contains("dry run"), "{text}");
    assert!(!fx.state.exists(), "dry run must not write state");
    assert_eq!(std::fs::read_to_string(&override_path).unwrap(), "");

    // Execute against the fixture sysfs with a fake modprobe:
    // state recorded first, then the sysfs writes land.
    let bin = fake_modprobe_bin(&fx.dir);
    let out = run_with_path(
        &[
            "vm",
            "vfio",
            &fx.registry,
            "win",
            "prepare",
            "--sysfs-root",
            sysfs_arg,
            "--state",
            state_arg,
            "--execute",
        ],
        &bin,
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("done: run:"), "{text}");
    assert!(text.contains("prepared; restore with:"), "{text}");
    assert!(text.contains("vm vfio"), "{text}");
    let recorded = std::fs::read_to_string(&fx.state).unwrap();
    assert!(recorded.contains("0000:01:00.0\tnvidia"), "{recorded}");
    assert!(
        recorded.contains("0000:01:00.1\tsnd_hda_intel"),
        "{recorded}"
    );
    assert_eq!(std::fs::read_to_string(&override_path).unwrap(), "vfio-pci");
    assert_eq!(
        std::fs::read_to_string(fx.sysfs.join("bus/pci/devices/0000:01:00.0/driver/unbind"))
            .unwrap(),
        "0000:01:00.0"
    );

    // Restore dry run keeps the state; execute rebinds the
    // recorded drivers and removes it.
    let out = run(&[
        "vm",
        "vfio",
        &fx.registry,
        "win",
        "restore",
        "--sysfs-root",
        sysfs_arg,
        "--state",
        state_arg,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(
        stdout(&out).contains("restore: write \"0000:01:00.0\""),
        "{}",
        stdout(&out)
    );
    assert!(fx.state.exists(), "dry-run restore keeps state");
    let out = run_with_path(
        &[
            "vm",
            "vfio",
            &fx.registry,
            "win",
            "restore",
            "--sysfs-root",
            sysfs_arg,
            "--state",
            state_arg,
            "--execute",
        ],
        &bin,
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains("restored; state"), "{}", stdout(&out));
    assert!(!fx.state.exists(), "clean restore removes state");
    assert_eq!(std::fs::read_to_string(&override_path).unwrap(), "\n");
    assert_eq!(
        std::fs::read_to_string(fx.sysfs.join("bus/pci/drivers/nvidia/bind")).unwrap(),
        "0000:01:00.0"
    );
}

#[cfg(unix)]
#[test]
fn restore_refuses_foreign_devices() {
    let fx = fixture();
    plant(&fx.sysfs, "vfio-pci", "vfio-pci");
    let sysfs_arg = fx.sysfs.to_str().unwrap();
    let state_arg = fx.state.to_str().unwrap();
    // One spec device and one foreign device in the record:
    // refused whole, dry-run and execute alike, state kept,
    // sysfs untouched.
    std::fs::write(
        &fx.state,
        "# crabbyfiles vfio prepared state v1\n\
         0000:01:00.0\tnvidia\n0000:02:00.0\tnvidia\n",
    )
    .unwrap();
    let bin = fake_modprobe_bin(&fx.dir);
    for extra in [&[][..], &["--execute"][..]] {
        let mut args = vec![
            "vm",
            "vfio",
            &fx.registry,
            "win",
            "restore",
            "--sysfs-root",
            sysfs_arg,
            "--state",
            state_arg,
        ];
        args.extend_from_slice(extra);
        let out = run_with_path(&args, &bin);
        assert_eq!(code(&out), 1, "{args:?}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("0000:02:00.0") && stderr(&out).contains("foreign"),
            "{args:?}: {}",
            stderr(&out)
        );
        assert!(fx.state.exists(), "refused restore keeps state");
        assert_eq!(
            std::fs::read_to_string(fx.sysfs.join("bus/pci/drivers/nvidia/bind")).unwrap(),
            "",
            "refused restore must not rebind anything"
        );
    }
}

#[test]
fn strict_args_validated_before_registry_read() {
    // A nonexistent registry proves validation happens
    // first: reading it would be rc1, never rc2.
    let missing = "/nonexistent-crabby-vm-vfio-registry/vms.txt";
    for args in [
        vec!["vm", "vfio"],
        vec!["vm", "vfio", missing],
        vec!["vm", "vfio", missing, "win"],
        vec!["vm", "vfio", missing, "win", "bogus"],
        vec!["vm", "vfio", "--bogus", "win", "plan"],
        vec!["vm", "vfio", missing, "--bogus", "plan"],
        vec!["vm", "vfio", missing, "win", "plan", "extra"],
        vec!["vm", "vfio", missing, "win", "plan", "--bogus"],
        vec!["vm", "vfio", missing, "win", "plan", "--state", "s.txt"],
        vec!["vm", "vfio", missing, "win", "plan", "--execute"],
        vec!["vm", "vfio", missing, "win", "status", "--state", "s.txt"],
        vec!["vm", "vfio", missing, "win", "status", "--execute"],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "status",
            "--romfile",
            "0000:01:00.0=/opt/gpu.rom",
        ],
        vec!["vm", "vfio", missing, "win", "prepare"],
        vec!["vm", "vfio", missing, "win", "prepare", "--execute"],
        vec!["vm", "vfio", missing, "win", "restore"],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "restore",
            "--state",
            "s.txt",
            "--romfile",
            "0000:01:00.0=/opt/gpu.rom",
        ],
        vec![
            "vm", "vfio", missing, "win", "prepare", "--state", "a.txt", "--state", "b.txt",
        ],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "plan",
            "--sysfs-root",
            "/tmp",
            "--sysfs-root",
            "/tmp",
        ],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "prepare",
            "--state",
            "s.txt",
            "--execute",
            "--execute",
        ],
        vec!["vm", "vfio", missing, "win", "plan", "--sysfs-root"],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "plan",
            "--sysfs-root",
            "--execute",
        ],
        vec!["vm", "vfio", missing, "win", "prepare", "--state"],
        vec!["vm", "vfio", missing, "win", "plan", "--romfile"],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "plan",
            "--romfile",
            "0000:01:00.0",
        ],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "plan",
            "--romfile",
            "not-an-addr=/opt/gpu.rom",
        ],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "plan",
            "--romfile",
            "0000:01:00.0=",
        ],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "plan",
            "--romfile",
            "0000:01:00.0=/opt/a.rom",
            "--romfile",
            "0000:01:00.0=/opt/b.rom",
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("usage:"), "{args:?}");
        assert!(stderr(&out).contains("vm vfio"), "{args:?}");
    }
    // Well-formed forms pass validation and only then read
    // the registry (rc1, not usage).
    for args in [
        vec!["vm", "vfio", missing, "win", "plan"],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "status",
            "--sysfs-root",
            "/tmp",
        ],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "prepare",
            "--state",
            "s.txt",
            "--romfile",
            "0000:01:00.0=/opt/gpu.rom",
            "--execute",
        ],
        vec![
            "vm",
            "vfio",
            missing,
            "win",
            "restore",
            "--state",
            "s.txt",
            "--execute",
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 1, "{args:?}: {}", stderr(&out));
    }
}
