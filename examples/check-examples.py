#!/usr/bin/env python3
"""Pin examples/hello-plugin to the real plugin host ABI.

The example is a public surface: users copy it as the starting point
for their own plugins. Nothing else validated it, so its manifest
permissions/commands, its host imports and command exports, and the
docs/PLUGINS.md host-function table could drift from the host
(crates/ui/src/plugin_wasm.rs imports, crates/ui/src/plugin.rs
capabilities) silently and the example would stop loading.

Static only: no wasm32 target or host run is needed. Building the
example and loading it in the app remain manual/CI-owed.
"""

import argparse
import re
import sys
import tomllib
from pathlib import Path


def host_imports(root: Path) -> set[str]:
    src = (root / "crates/ui/src/plugin_wasm.rs").read_text()
    return set(re.findall(r'\badd\(\s*"([a-z_]+)",', src))


def capabilities(root: Path) -> set[str]:
    src = (root / "crates/ui/src/plugin.rs").read_text()
    block = re.search(r"pub fn as_str.*?\n    \}", src, re.S)
    if not block:
        return set()
    return set(re.findall(r'=> "([a-z.]+)"', block.group(0)))


def problems(root: Path) -> list[str]:
    out: list[str] = []
    host = host_imports(root)
    caps = capabilities(root)
    if len(host) < 5:
        out.append(f"host import extraction found only {sorted(host)}")
    if len(caps) < 5:
        out.append(f"capability extraction found only {sorted(caps)}")

    ex = root / "examples/hello-plugin"
    manifest = tomllib.loads((ex / "plugin.toml").read_text())
    plugin = manifest.get("plugin", {})
    for field in ("id", "name", "version", "entry"):
        if not plugin.get(field):
            out.append(f"plugin.toml missing plugin.{field}")
    if plugin.get("id") != ex.name:
        out.append(f"plugin.id {plugin.get('id')!r} != folder {ex.name!r}")
    perms = set(plugin.get("permissions", []))
    unknown = perms - caps
    if unknown:
        out.append(f"plugin.toml permissions not real capabilities: {sorted(unknown)}")

    lib = (ex / "src/lib.rs").read_text()
    extern = re.search(r'extern "C" \{(.*?)\n\}', lib, re.S)
    imports = set(re.findall(r"fn ([a-z_]+)\(", extern.group(1))) if extern else set()
    if not imports:
        out.append("no host imports found in example lib.rs extern block")
    stray = imports - host
    if stray:
        out.append(f"example imports host functions that do not exist: {sorted(stray)}")
    if 'wasm_import_module = "crabby"' not in lib:
        out.append('example lib.rs must import from module "crabby"')

    exports = set(re.findall(r"pub extern \"C\" fn (command_[a-z_]+)\(", lib))
    commands = manifest.get("command", {})
    if not commands:
        out.append("plugin.toml declares no commands")
    for cid, cmd in commands.items():
        export = "command_" + cid.replace("-", "_").replace(".", "_")
        if export not in exports:
            out.append(f"command {cid!r} has no {export} export in lib.rs")
        if not cmd.get("title"):
            out.append(f"command {cid!r} missing title")
        requires = set(cmd.get("requires", []))
        if requires - caps:
            out.append(f"command {cid!r} requires unknown caps {sorted(requires - caps)}")
        if not requires <= perms:
            out.append(
                f"command {cid!r} requires {sorted(requires - perms)} "
                "not requested in plugin.permissions (host refuses to load)"
            )
    declared = {"command_" + c.replace("-", "_").replace(".", "_") for c in commands}
    if exports - declared:
        out.append(f"lib.rs exports undeclared commands: {sorted(exports - declared)}")

    readme = (ex / "README.md").read_text()
    entry = plugin.get("entry", "")
    if entry and f"-o {entry}" not in readme:
        out.append(f"README build command does not produce entry {entry!r}")
    if "docs/PLUGINS.md" not in readme:
        out.append("README does not point at docs/PLUGINS.md")

    doc = (root / "docs/PLUGINS.md").read_text()
    documented = set(re.findall(r"^\| `([a-z_]+)\(", doc, re.M))
    if documented != host:
        out.append(
            "docs/PLUGINS.md host table != host imports: "
            f"undocumented={sorted(host - documented)} "
            f"documented-but-absent={sorted(documented - host)}"
        )
    return out


def main() -> int:
    ap = argparse.ArgumentParser(allow_abbrev=False)
    ap.add_argument("--root", default=str(Path(__file__).resolve().parent.parent))
    if sum(a == "--root" or a.startswith("--root=") for a in sys.argv[1:]) > 1:
        ap.error("--root given more than once")
    args = ap.parse_args()
    root = Path(args.root)
    bad = problems(root)
    for p in bad:
        print(f"check-examples: {p}", file=sys.stderr)
    if bad:
        return 1
    print(
        f"check-examples: OK ({len(host_imports(root))} host imports, "
        f"{len(capabilities(root))} capabilities, example in lockstep)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
