//! crabby-compat CLI: detection and dry-run plans only.
//! Nothing here launches Wine, Proton, or QEMU.

use crabby_compat::detection::{classify_windows_binary, detect_runtimes, ProbeRoots};
use crabby_compat::launch::{build_launch_plan, LaunchRequest, RuntimeChoice};
use crabby_compat::learning::classify_failure;
use crabby_compat::vm::{build_vm_plan, detect_qemu, HostCaps, SeamlessVmSpec};
use std::path::PathBuf;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  crabby-compat detect\n  crabby-compat plan <program.exe> [--wine|--proton] [--prefix DIR]\n  crabby-compat vm-plan [name]\n  crabby-compat classify <exit-code> <stderr text...>"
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
        _ => usage(),
    }
}
