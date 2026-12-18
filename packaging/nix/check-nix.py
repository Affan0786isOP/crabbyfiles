#!/usr/bin/env python3
"""Static Nix packaging check -- NOT a `nix build` run.

No nix exists on the dev VM, so this guards what can be verified
honestly without it, and fails on drift between
packaging/nix/package.nix, flake.nix, and the tree:

- pname/version match crates/app/Cargo.toml; cargoBuildFlags builds
  that package; cargoLock points at the committed Cargo.lock;
- every file postInstall installs exists (desktop file, scalable +
  sized icons for each size in the loop, LICENSE);
- meta license matches the LICENSE file, mainProgram matches the
  wrapped binary, platforms stays linux (this derivation is
  X11/XWayland only), and the description makes no
  zero-dependency claim (audited RustCrypto/dalek deps exist);
- flake.nix callPackages this derivation, exposes it as default,
  and its app program path names the same binary.

Still owed on a real Nix/NixOS host before any nixpkgs submission:
`nix build` + `nix flake check` and a run of the wrapped binary.
This script never claims that proof. Stdlib only; exit 1 on drift.
"""
import argparse
import pathlib
import re
import sys


def field(text, name):
    m = re.search(rf'^\s*{name}\s*=\s*"([^"]*)"\s*;', text, re.M)
    return m.group(1) if m else None


def main():
    ap = argparse.ArgumentParser(allow_abbrev=False)
    ap.add_argument("--root", default=str(
        pathlib.Path(__file__).resolve().parents[2]))
    if sum(a == "--root" or a.startswith("--root=") for a in sys.argv[1:]) > 1:
        ap.error("--root given more than once")
    root = pathlib.Path(ap.parse_args().root)
    errors = []

    def err(msg):
        errors.append(msg)

    pkg_path = root / "packaging/nix/package.nix"
    flake_path = root / "flake.nix"
    cargo_path = root / "crates/app/Cargo.toml"
    for p in (pkg_path, flake_path, cargo_path, root / "LICENSE",
              root / "Cargo.lock"):
        if not p.is_file():
            err(f"missing {p.relative_to(root)}")
    if errors:
        print("\n".join(errors))
        return 1
    pkg = pkg_path.read_text()
    flake = flake_path.read_text()
    cargo = cargo_path.read_text()

    def cargo_field(name):
        m = re.search(rf'^{name}\s*=\s*"([^"]*)"', cargo, re.M)
        return m.group(1) if m else None

    cargo_name = cargo_field("name")
    cargo_version = cargo_field("version")
    if field(pkg, "pname") != cargo_name:
        err(f"pname {field(pkg, 'pname')!r} != Cargo name {cargo_name!r}")
    if field(pkg, "version") != cargo_version:
        err(f"version desync: package.nix {field(pkg, 'version')!r} "
            f"!= Cargo.toml {cargo_version!r}")
    m = re.search(r'cargoBuildFlags\s*=\s*\[(.*?)\]', pkg, re.S)
    flags = re.findall(r'"([^"]*)"', m.group(1)) if m else []
    if flags != ["--package", cargo_name]:
        err(f"cargoBuildFlags {flags} != [--package {cargo_name}]")
    if "cargoLock.lockFile = ../../Cargo.lock;" not in pkg:
        err("cargoLock.lockFile must pin ../../Cargo.lock")

    # Files postInstall installs must exist; expand the icon-size loop.
    sizes = []
    m = re.search(r'for size in ([\d ]+); do', pkg)
    if m:
        sizes = m.group(1).split()
    if not sizes:
        err("icon size loop not found in postInstall")
    for src in re.findall(r'install -Dm644 (\S+)', pkg):
        if "$size" in src:
            for size in sizes:
                rel = src.replace("$size", size)
                if not (root / rel).is_file():
                    err(f"postInstall installs missing file {rel}")
        elif not (root / src).is_file():
            err(f"postInstall installs missing file {src}")

    if "MIT License" in (root / "LICENSE").read_text()[:200]:
        if "license = lib.licenses.mit;" not in pkg:
            err("meta.license must be lib.licenses.mit (LICENSE is MIT)")
    m = re.search(r'wrapProgram \$out/bin/(\S+)', pkg)
    wrapped = m.group(1) if m else None
    if field(pkg, "mainProgram") != wrapped:
        err(f"mainProgram {field(pkg, 'mainProgram')!r} != wrapped "
            f"binary {wrapped!r}")
    if "platforms = lib.platforms.linux;" not in pkg:
        err("meta.platforms must stay lib.platforms.linux")
    desc = field(pkg, "description") or ""
    if re.search(r'zero[- ]depend|no dependencies', desc, re.I):
        err("description revives the false zero-dependency claim")

    if "callPackage ./packaging/nix/package.nix" not in flake:
        err("flake.nix must callPackage ./packaging/nix/package.nix")
    if "default = crabbyfiles;" not in flake:
        err("flake.nix must expose the derivation as default package")
    if f"/bin/{wrapped}" not in flake:
        err(f"flake.nix app program must end /bin/{wrapped}")
    for system in re.findall(r'"([a-z0-9_]+-[a-z]+)"', flake):
        if not system.endswith("-linux"):
            err(f"flake system {system} is not linux")

    if errors:
        print("check-nix: FAIL")
        print("\n".join(errors))
        return 1
    print(f"check-nix: OK (pname {cargo_name} {cargo_version}, "
          f"{len(sizes)} icon sizes, flake wiring pinned)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
