//! Deterministic fixture report consumed by
//! tools/render-compat-screenshots.py. Builds a fixture Steam /
//! Bottles / PATH tree in a temp dir, runs real detection, a real
//! launch plan, failure learning, and a VM plan over it, and
//! prints `key=value` lines. Screenshots render this output, so
//! what they show is what the code actually computed.

use crabby_compat::detection::{detect_runtimes, BinaryKind, ProbeRoots};
use crabby_compat::launch::{build_launch_plan, LaunchRequest};
use crabby_compat::learning::{FailureStore, LearningConsent};
use crabby_compat::vm::{
    build_vm_plan, HostCaps, SeamlessVmSpec, SharedFolder, SharedFolderBackend,
};
use std::path::{Path, PathBuf};

fn make_exe(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn main() {
    let home = std::env::temp_dir().join(format!("crabby-compat-report-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let steam = home.join(".local/share/Steam");
    make_exe(&steam.join("steamapps/common/Proton 9.0/proton"));
    make_exe(&steam.join("steamapps/common/Proton - Experimental/proton"));
    make_exe(&steam.join("compatibilitytools.d/GE-Proton9-20/proton"));
    make_exe(&home.join(".local/share/bottles/runners/wine-ge-8-26/bin/wine"));
    let bindir = home.join("bin");
    make_exe(&bindir.join("wine"));

    let roots = ProbeRoots {
        home: home.clone(),
        path_dirs: vec![bindir],
        extra_steam_roots: vec![],
    };
    let installs = detect_runtimes(&roots);
    println!("runtime_count={}", installs.len());
    for (i, r) in installs.iter().enumerate() {
        println!(
            "runtime.{i}={}|{}|{}",
            r.name,
            r.kind.label(),
            r.source.label()
        );
    }

    // Failure learning (opted in for this fixture): Proton 9.0
    // keeps missing a DLL for this game, GE-Proton runs it. Auto
    // plan must follow the evidence.
    let program = PathBuf::from("/games/Starfall.exe");
    let mut store = FailureStore::with_consent(LearningConsent::On);
    for i in 0..2 {
        store.record_failure(
            &program,
            "proton:Proton 9.0",
            Some(1),
            "err:module:import_dll Library VCRUNTIME140.dll not found",
            1_700_000_000 + i,
        );
    }
    store.record_success(&program, "proton:GE-Proton9-20");
    store.record_success(&program, "proton:GE-Proton9-20");
    let rec = store.recommend(&program, &installs);
    println!(
        "recommendation={}",
        installs
            .iter()
            .find(|r| Some(&r.id) == rec.runtime_id.as_ref())
            .map(|r| r.name.as_str())
            .unwrap_or("none")
    );
    for (i, reason) in rec.reasons.iter().enumerate() {
        println!("reason.{i}={reason}");
    }

    let req = LaunchRequest::new(
        program.clone(),
        BinaryKind::PeExecutable,
        home.join(".local/share/crabby/compat/starfall"),
    );
    let plan = build_launch_plan(&req, &installs, Some(&store)).unwrap();
    println!("plan_runtime={}", plan.runtime_name);
    println!("plan_argv={}", plan.argv.join(" "));
    for (i, (k, v)) in plan.env.iter().enumerate() {
        // Show env keys with the fixture home shortened for display.
        let v = v.replace(&home.to_string_lossy().into_owned(), "~");
        println!("plan_env.{i}={k}={v}");
    }

    let mut spec = SeamlessVmSpec::windows_default(
        "windows-apps",
        home.join(".local/share/crabby/vm/windows-apps.qcow2"),
    );
    spec.shared_folders.push(SharedFolder {
        host_path: home.join("Documents"),
        tag: "documents".into(),
        read_only: true,
        backend: SharedFolderBackend::NineP,
    });
    let host = HostCaps {
        kvm_available: true,
        host_ram_mib: 32768,
        host_cpus: 8,
        qemu_present: true,
        virtiofsd_present: false,
        swtpm_present: false,
    };
    let vm = build_vm_plan(&spec, &host, "qemu-system-x86_64").unwrap();
    println!("vm_name={}", spec.name);
    println!(
        "vm_summary={} vCPU - {} GiB RAM - {} GiB disk - KVM {}",
        spec.vcpus,
        spec.ram_mib / 1024,
        spec.disk_gib,
        if vm.kvm { "on" } else { "off" }
    );
    println!("vm_state=Seamless ready (after guest agent connects)");
    for (i, step) in vm.steps.iter().enumerate() {
        println!(
            "vm_step.{i}={}",
            step.replace(&home.to_string_lossy().into_owned(), "~")
        );
    }
    let _ = std::fs::remove_dir_all(&home);
}
