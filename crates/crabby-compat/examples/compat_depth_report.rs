//! Deterministic fixture report for the compat-depth screenshots
//! (crates/crabby-compat/tools/render-depth-screenshots.py).
//! Builds fixture prefixes, a profile store, association inputs,
//! and qcow2 images in a temp dir, runs the real inspection /
//! resolution / decision / planning code over them, and prints
//! `key=value` lines. Screenshots render this output, so what
//! they show is what the code actually computed.

use crabby_compat::association::{decide_open, AssociationTable, OpenDecision};
use crabby_compat::detection::BinaryKind;
use crabby_compat::launch::{build_launch_plan, LaunchRequest};
use crabby_compat::prefix::inspect_prefix;
use crabby_compat::profile::{
    apply_to_request, AppProfile, CompatSettings, DllMode, DllOverride, ProfileMatch,
    ProfileRuntime, ProfileStore, WindowsVersion,
};
use crabby_compat::vm::{GuestOs, VmState};
use crabby_compat::vmimage::{
    inspect_image, plan_snapshot_revert, validate_backing_chain, Snapshot, SnapshotKind, VmImage,
    VmImageRegistry,
};
use crabby_compat::{RuntimeInstall, RuntimeKind, RuntimeSource};
use std::path::{Path, PathBuf};

fn make_wine_tree(root: &Path) {
    std::fs::create_dir_all(root.join("drive_c/windows/system32")).unwrap();
    std::fs::create_dir_all(root.join("drive_c/windows/syswow64")).unwrap();
    std::fs::create_dir_all(root.join("drive_c/Games/Starfall")).unwrap();
    std::fs::write(root.join("system.reg"), "WINE REGISTRY\n").unwrap();
    std::fs::write(
        root.join("user.reg"),
        "WINE REGISTRY\n\n[Software\\\\Wine]\n\"Version\"=\"win10\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("dosdevices")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../drive_c", root.join("dosdevices/c:")).unwrap();
        std::os::unix::fs::symlink("/", root.join("dosdevices/z:")).unwrap();
    }
}

fn pe_bytes() -> Vec<u8> {
    let mut b = vec![0u8; 0x100];
    b[0] = b'M';
    b[1] = b'Z';
    b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b[0x80..0x84].copy_from_slice(b"PE\0\0");
    b[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    b
}

fn qcow2_bytes(virtual_gib: u64, backing: Option<&str>, snapshots: u32) -> Vec<u8> {
    let mut b = vec![0u8; 1024];
    b[0..4].copy_from_slice(b"QFI\xfb");
    b[4..8].copy_from_slice(&3u32.to_be_bytes());
    b[20..24].copy_from_slice(&16u32.to_be_bytes());
    b[24..32].copy_from_slice(&(virtual_gib * 1024 * 1024 * 1024).to_be_bytes());
    b[56..60].copy_from_slice(&snapshots.to_be_bytes());
    if let Some(backing) = backing {
        let off = 512usize;
        b[8..16].copy_from_slice(&(off as u64).to_be_bytes());
        b[16..20].copy_from_slice(&(backing.len() as u32).to_be_bytes());
        b[off..off + backing.len()].copy_from_slice(backing.as_bytes());
    }
    b
}

fn main() {
    let home = std::env::temp_dir().join(format!("crabby-compat-depth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();

    // --- prefixes: one Wine, one Proton compatdata, one partial
    let wine_pfx = home.join("compat/legacy-apps");
    make_wine_tree(&wine_pfx);
    let proton_pfx = home.join("compat/starfall");
    make_wine_tree(&proton_pfx.join("pfx"));
    std::fs::write(proton_pfx.join("version"), "9.0-4\n").unwrap();
    let partial = home.join("compat/interrupted");
    std::fs::create_dir_all(partial.join("drive_c")).unwrap();
    for (i, path) in [&proton_pfx, &wine_pfx, &partial].iter().enumerate() {
        let got = inspect_prefix(path);
        println!(
            "prefix.{i}={}|{}|{}|{}",
            path.file_name().unwrap().to_string_lossy(),
            got.kind.map(|k| k.label()).unwrap_or("unknown"),
            got.health.label(),
            got.arch.map(|a| a.label()).unwrap_or("-"),
        );
        for (j, w) in got.warnings.iter().enumerate() {
            println!("prefix.{i}.warning.{j}={w}");
        }
    }
    let proton = inspect_prefix(&proton_pfx);
    println!(
        "prefix_proton_version={}",
        proton.proton_version.as_deref().unwrap_or("-")
    );
    println!(
        "prefix_windows_version={}",
        proton.windows_version.as_deref().unwrap_or("-")
    );

    // --- per-app profile resolution + application to a plan
    let mut store = ProfileStore::new();
    store.global.dxvk = Some(true);
    store.global.fsync = Some(true);
    store
        .add(AppProfile {
            id: "starfall".into(),
            name: "Starfall".into(),
            matcher: ProfileMatch::FileName("starfall.exe".into()),
            settings: CompatSettings {
                runtime: Some(ProfileRuntime::ById("proton:GE-Proton9-20".into())),
                prefix_id: Some("starfall".into()),
                dxvk: Some(false),
                dll_overrides: vec![DllOverride {
                    dll: "d3d11".into(),
                    mode: DllMode::NativeThenBuiltin,
                }],
                env: vec![("DXVK_HUD".into(), "fps".into())],
                windows_version: Some(WindowsVersion::Win10),
                ..Default::default()
            },
            notes: String::new(),
        })
        .unwrap();
    let program = PathBuf::from("/games/Starfall.exe");
    let resolved = store.resolve(&program);
    for (i, line) in resolved.provenance.iter().enumerate() {
        println!("provenance.{i}={line}");
    }
    let mut req = LaunchRequest::new(
        program.clone(),
        BinaryKind::PeExecutable,
        proton_pfx.clone(),
    );
    let notes = apply_to_request(&resolved, &mut req);
    for (i, note) in notes.iter().enumerate() {
        println!("profile_note.{i}={note}");
    }
    let ge = RuntimeInstall {
        id: "proton:GE-Proton9-20".into(),
        kind: RuntimeKind::GeProton,
        name: "GE-Proton9-20".into(),
        version: "9-20".into(),
        executable: home.join("compatibilitytools.d/GE-Proton9-20/proton"),
        source: RuntimeSource::SteamCompatibilityTools,
        steam_root: Some(home.join(".local/share/Steam")),
    };
    let plan = build_launch_plan(&req, &[ge], None).unwrap();
    println!("plan_runtime={}", plan.runtime_name);
    println!(
        "plan_argv={}",
        plan.argv
            .join(" ")
            .replace(&home.to_string_lossy().into_owned(), "~")
    );
    for (i, (k, v)) in plan.env.iter().enumerate() {
        println!(
            "plan_env.{i}={k}={}",
            v.replace(&home.to_string_lossy().into_owned(), "~")
        );
    }

    // --- association decisions
    let table = AssociationTable::new();
    match decide_open(
        Path::new("/games/Starfall.exe"),
        &pe_bytes(),
        &table,
        Some(&store),
    ) {
        OpenDecision::Launch { reasons, .. } => {
            println!("assoc_exe=Launch: {}", reasons.join(" · "))
        }
        other => println!("assoc_exe={other:?}"),
    }
    match decide_open(
        Path::new("/games/fake.exe"),
        b"plain text renamed to .exe",
        &table,
        None,
    ) {
        OpenDecision::Reject { reason } => println!("assoc_fake=Rejected: {reason}"),
        other => println!("assoc_fake={other:?}"),
    }

    // --- VM image, backing chain, snapshot tree + revert plan
    let vm_dir = home.join("vm");
    std::fs::create_dir_all(&vm_dir).unwrap();
    std::fs::write(vm_dir.join("windows-base.qcow2"), qcow2_bytes(64, None, 0)).unwrap();
    std::fs::write(
        vm_dir.join("windows-apps.qcow2"),
        qcow2_bytes(64, Some("windows-base.qcow2"), 2),
    )
    .unwrap();
    let image_path = vm_dir.join("windows-apps.qcow2");
    let got = inspect_image(&image_path);
    let header = got.qcow2.as_ref().unwrap();
    println!(
        "image=windows-apps.qcow2|{} v{}|{} GiB virtual|{} internal snapshots",
        got.format.label(),
        header.version,
        header.virtual_size_bytes / (1024 * 1024 * 1024),
        header.internal_snapshots
    );
    println!(
        "chain={} images, ok",
        validate_backing_chain(&image_path).unwrap().len()
    );
    let mut reg = VmImageRegistry::new();
    reg.add_image(VmImage {
        id: "win".into(),
        name: "Windows apps".into(),
        path: image_path,
        guest: GuestOs::Windows,
        created_unix: 1_700_000_000,
        notes: String::new(),
    })
    .unwrap();
    for (id, name, parent) in [
        ("s1", "clean-install", None),
        ("s2", "after-updates", Some("s1")),
    ] {
        reg.add_snapshot(Snapshot {
            id: id.into(),
            image_id: "win".into(),
            name: name.into(),
            parent: parent.map(|p| p.to_string()),
            kind: SnapshotKind::Internal,
            overlay_path: None,
            created_unix: 1_700_000_100,
            description: String::new(),
        })
        .unwrap();
    }
    for (i, s) in reg.snapshots().iter().enumerate() {
        println!(
            "snapshot.{i}={}|{}|parent {}",
            s.name,
            s.kind.label(),
            s.parent.as_deref().unwrap_or("none")
        );
    }
    let revert = plan_snapshot_revert(&reg, "s1", VmState::Stopped, "qemu-img").unwrap();
    println!(
        "revert_argv={}",
        revert
            .argv
            .unwrap()
            .join(" ")
            .replace(&home.to_string_lossy().into_owned(), "~")
    );
    for (i, w) in revert.warnings.iter().enumerate() {
        println!("revert_warning.{i}={w}");
    }
    let _ = std::fs::remove_dir_all(&home);
}
