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

import os
import stat
import argparse
import re
import sys
import tomllib
from pathlib import Path


MAX_READ_BYTES = 8 * 1024 * 1024


def _read_bounded(path, limit, head=False):
    """Read at most limit bytes from a regular file, refusing
    non-regular files (a fifo in the checked tree must not hang the
    checker) and files over the limit (proven by reading limit+1
    bytes, not by trusting metadata)."""
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0))
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise OSError(f"refusing to read non-regular file: {path}")
        chunks, total = [], 0
        while total < limit + (0 if head else 1):
            chunk = os.read(fd, min(65536, limit + (0 if head else 1) - total))
            if not chunk:
                break
            chunks.append(chunk)
            total += len(chunk)
        if not head and total > limit:
            raise OSError(f"file exceeds {limit} bytes: {path}")
        return b"".join(chunks)
    finally:
        os.close(fd)


def read_text_bounded(path, errors="strict"):
    return _read_bounded(path, MAX_READ_BYTES).decode("utf-8", errors)


def read_bytes_bounded(path):
    return _read_bounded(path, MAX_READ_BYTES)


def read_head_bounded(path, count):
    return _read_bounded(path, count, head=True)


def host_imports(root: Path) -> set[str]:
    src = read_text_bounded((root / "crates/ui/src/plugin_wasm.rs"))
    return set(re.findall(r'\badd\(\s*"([a-z_]+)",', src))


def capabilities(root: Path) -> set[str]:
    src = read_text_bounded((root / "crates/ui/src/plugin.rs"))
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
    manifest = tomllib.loads(read_text_bounded((ex / "plugin.toml")))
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

    lib = read_text_bounded((ex / "src/lib.rs"))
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

    readme = read_text_bounded((ex / "README.md"))
    entry = plugin.get("entry", "")
    if entry and f"-o {entry}" not in readme:
        out.append(f"README build command does not produce entry {entry!r}")
    if "docs/PLUGINS.md" not in readme:
        out.append("README does not point at docs/PLUGINS.md")

    doc = read_text_bounded((root / "docs/PLUGINS.md"))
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
    try:
        raise SystemExit(main())
    except (OSError, UnicodeDecodeError) as exc:
        print(f"cannot read checked tree: {exc}", file=sys.stderr)
        raise SystemExit(1)
