//! crabby-compat CLI: detection and dry-run plans only.
//! Nothing here launches Wine, Proton, or QEMU.

use crabby_compat::association::{decide_open, AssociationTable, OpenDecision};
use crabby_compat::detection::{classify_windows_binary, detect_runtimes, ProbeRoots};
use crabby_compat::launch::{build_launch_plan, LaunchRequest, RuntimeChoice};
use crabby_compat::learning::classify_failure;
use crabby_compat::lifecycle::observed_state;
use crabby_compat::prefix::inspect_prefix;
use crabby_compat::probe::{plan_version_probe, read_proton_version_file};
use crabby_compat::profile::profile_templates;
use crabby_compat::vm::{build_vm_plan, detect_qemu, HostCaps, SeamlessVmSpec};
use crabby_compat::vmimage::{inspect_image, validate_backing_chain};
use std::path::PathBuf;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  crabby-compat detect\n  crabby-compat plan <program.exe> [--wine|--proton] [--prefix DIR]\n  crabby-compat open <program.exe>   (association target; dry-run plan only)\n  crabby-compat prefix inspect <dir>
  crabby-compat probe-plan [runtime-id-substring]  (argv plan only; not executed)\n  crabby-compat assoc decide <file>\n  crabby-compat image inspect <disk.qcow2>\n  crabby-compat profile templates\n  crabby-compat vm-plan [name]\n  crabby-compat classify <exit-code> <stderr text...>"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let roots = ProbeRoots::from_env();
    match args.first().map(String::as_str) {
        Some("detect") => {
            let found = detect_runtimes(&roots);
            if found.is_empty() {
                println!("no Proton/Wine runtime detected");
            }
            for r in &found {
                println!(
                    "{}  [{} via {}]  {}",
                    r.name,
                    r.kind.label(),
                    r.source.label(),
                    r.executable.display()
                );
            }
            match detect_qemu(&roots.path_dirs) {
                Some(q) => println!("QEMU: {}", q.display()),
                None => println!("QEMU: not found on PATH"),
            }
            println!(
                "KVM: {}",
                if std::path::Path::new("/dev/kvm").exists() {
                    "available"
                } else {
                    "not available"
                }
            );
            ExitCode::SUCCESS
        }
        Some("plan") => {
            let Some(program) = args.get(1) else {
                return usage();
            };
            let program = PathBuf::from(program);
            let head = std::fs::read(&program).unwrap_or_default();
            let head = &head[..head.len().min(4096)];
            let (kind, arch) = classify_windows_binary(&program, head);
            println!(
                "program: {} ({kind:?}{})",
                program.display(),
                arch.map(|a| format!(", {}", a.label())).unwrap_or_default()
            );
            let mut prefix = roots.home.join(".local/share/crabby/compat/default");
            let mut choice = RuntimeChoice::Auto;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--wine" => choice = RuntimeChoice::WineOnly,
                    "--proton" => choice = RuntimeChoice::ProtonOnly,
                    "--prefix" => {
                        i += 1;
                        if let Some(p) = args.get(i) {
                            prefix = PathBuf::from(p);
                        }
                    }
                    other => {
                        eprintln!("unknown flag {other}");
                        return usage();
                    }
                }
                i += 1;
            }
            let mut req = LaunchRequest::new(program, kind, prefix);
            req.program_arch = arch;
            req.choice = choice;
            let installs = detect_runtimes(&roots);
            match build_launch_plan(&req, &installs, None) {
                Ok(plan) => {
                    println!("runtime: {} ({})", plan.runtime_name, plan.runtime_id);
                    for r in &plan.reasons {
                        println!("  why: {r}");
                    }
                    println!("argv (dry run, not executed): {:?}", plan.argv);
                    match &plan.cwd {
                        Some(cwd) => println!("cwd: {}", cwd.display()),
                        None => println!("cwd: (undetermined; executor must choose)"),
                    }
                    for (k, v) in &plan.env {
                        println!("  env {k}={v}");
                    }
                    for c in &plan.checks {
                        println!("  check [{}] {}: {}", c.status.label(), c.label, c.detail);
                    }
                    if plan.is_blocked() {
                        println!("  BLOCKED: preflight found a blocking problem");
                    }
                    for w in &plan.warnings {
                        println!("  warning: {w}");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("cannot plan launch: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("probe-plan") => {
            let needle = args.get(1).map(String::as_str).unwrap_or("");
            let installs = detect_runtimes(&roots);
            let mut shown = 0;
            for install in installs.iter().filter(|i| i.id.contains(needle)) {
                shown += 1;
                match plan_version_probe(install) {
                    Ok(plan) => {
                        println!(
                            "{}: argv (dry run, not executed): {:?}",
                            install.name, plan.argv
                        );
                        for (k, v) in &plan.env {
                            println!("  env {k}={v}");
                        }
                        println!("  timeout: {}s", plan.timeout_secs);
                    }
                    Err(unavailable) => {
                        println!("{}: {unavailable}", install.name);
                        match read_proton_version_file(install) {
                            Some(v) => println!("  version file: {v}"),
                            None => println!("  version file: (none found)"),
                        }
                    }
                }
            }
            if shown == 0 {
                println!("no detected runtime matches {needle:?}");
                return ExitCode::from(1);
            }
            ExitCode::SUCCESS
        }
        Some("vm-plan") => {
            let name = args.get(1).map(String::as_str).unwrap_or("windows-apps");
            let disk = roots
                .home
                .join(format!(".local/share/crabby/vm/{name}.qcow2"));
            let spec = SeamlessVmSpec::windows_default(name, disk);
            let host = HostCaps::probe(&roots.path_dirs);
            let qemu = detect_qemu(&roots.path_dirs)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| "qemu-system-x86_64".into());
            match build_vm_plan(&spec, &host, &qemu) {
                Ok(plan) => {
                    println!("seamless VM plan for {name} (dry run, not executed)");
                    println!("argv: {:?}", plan.argv);
                    for s in &plan.steps {
                        println!("  step: {s}");
                    }
                    for w in &plan.warnings {
                        println!("  warning: {w}");
                    }
                    ExitCode::SUCCESS
                }
                Err(v) => {
                    for e in &v.errors {
                        eprintln!("error: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        Some("classify") => {
            let code: Option<i32> = args.get(1).and_then(|s| s.parse().ok());
            let text = args[2.min(args.len())..].join(" ");
            println!("{}", classify_failure(code, &text).label());
            ExitCode::SUCCESS
        }

        Some("open") | Some("assoc") => {
            // `open <file>` is the .desktop Exec target; `assoc
            // decide <file>` is the same decision spelled out.
            // Both stop at a dry-run plan: nothing is launched.
            let file = if args[0] == "assoc" {
                if args.get(1).map(String::as_str) != Some("decide") {
                    return usage();
                }
                args.get(2)
            } else {
                args.get(1)
            };
            let Some(file) = file else { return usage() };
            let path = PathBuf::from(file);
            let head = std::fs::read(&path).unwrap_or_default();
            let head = &head[..head.len().min(65536)];
            match decide_open(&path, head, &AssociationTable::new(), None) {
                OpenDecision::Launch {
                    kind,
                    arch,
                    reasons,
                    ..
                } => {
                    println!(
                        "{}: {kind:?}{}",
                        path.display(),
                        arch.map(|a| format!(", {}", a.label())).unwrap_or_default()
                    );
                    for r in &reasons {
                        println!("  {r}");
                    }
                    let prefix = roots.home.join(".local/share/crabby/compat/default");
                    let req = LaunchRequest::new(path, kind, prefix);
                    let installs = detect_runtimes(&roots);
                    match build_launch_plan(&req, &installs, None) {
                        Ok(plan) => {
                            println!("runtime: {} ({})", plan.runtime_name, plan.runtime_id);
                            println!("argv (dry run, not executed): {:?}", plan.argv);
                            for w in &plan.warnings {
                                println!("  warning: {w}");
                            }
                            ExitCode::SUCCESS
                        }
                        Err(e) => {
                            eprintln!("cannot plan launch: {e}");
                            ExitCode::from(1)
                        }
                    }
                }
                OpenDecision::AskUser { reason } => {
                    println!("ask user: {reason}");
                    ExitCode::SUCCESS
                }
                OpenDecision::SeamlessVm { reason } => {
                    println!("seamless VM: {reason}");
                    ExitCode::SUCCESS
                }
                OpenDecision::Reject { reason } => {
                    eprintln!("not opening: {reason}");
                    ExitCode::from(1)
                }
            }
        }
        Some("prefix") => {
            if args.get(1).map(String::as_str) != Some("inspect") {
                return usage();
            }
            let Some(dir) = args.get(2) else {
                return usage();
            };
            let got = inspect_prefix(&PathBuf::from(dir));
            println!("path: {}", got.path.display());
            println!("kind: {}", got.kind.map(|k| k.label()).unwrap_or("unknown"));
            println!("health: {}", got.health.label());
            println!(
                "lifecycle state supported by inspection: {}",
                observed_state(&got.health).label()
            );
            if let Some(arch) = got.arch {
                println!("arch (inferred): {}", arch.label());
            }
            if let Some(v) = &got.windows_version {
                println!("windows version (user.reg): {v}");
            }
            if let Some(v) = &got.proton_version {
                println!("proton version file: {v}");
            }
            for m in &got.drive_mappings {
                println!("drive {}: -> {}", m.letter, m.target.display());
            }
            println!(
                "size: {} MiB{}",
                got.size_bytes / (1024 * 1024),
                if got.size_truncated {
                    " (at least)"
                } else {
                    ""
                }
            );
            for w in &got.warnings {
                println!("warning: {w}");
            }
            ExitCode::SUCCESS
        }
        Some("image") => {
            if args.get(1).map(String::as_str) != Some("inspect") {
                return usage();
            }
            let Some(file) = args.get(2) else {
                return usage();
            };
            let path = PathBuf::from(file);
            let got = inspect_image(&path);
            println!("path: {}", got.path.display());
            println!(
                "format: {}{}",
                got.format.label(),
                if got.format_verified {
                    " (verified by header)"
                } else {
                    " (by extension only)"
                }
            );
            println!(
                "size on disk: {} MiB",
                got.size_on_disk_bytes / (1024 * 1024)
            );
            if let Some(h) = &got.qcow2 {
                println!("qcow2 version: {}", h.version);
                println!(
                    "virtual size: {} GiB",
                    h.virtual_size_bytes / (1024 * 1024 * 1024)
                );
                println!("internal snapshots: {}", h.internal_snapshots);
                if let Some(backing) = &h.backing_file {
                    println!("backing file: {backing}");
                }
            }
            match validate_backing_chain(&path) {
                Ok(chain) => println!("backing chain: {} image(s), ok", chain.len()),
                Err(e) => println!("backing chain: {e}"),
            }
            for w in &got.warnings {
                println!("warning: {w}");
            }
            if got.exists {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Some("profile") => {
            if args.get(1).map(String::as_str) != Some("templates") {
                return usage();
            }
            for t in profile_templates() {
                println!("{}  {}", t.id, t.name);
                println!("  {}", t.notes);
            }
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
