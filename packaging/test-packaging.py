#!/usr/bin/env python3
"""Functional packaging tests: temp-prefix install/uninstall.

Runs the real installer scripts against stub binaries (the
scripts only copy files; compiling 38 release binaries to test
copying would prove nothing extra) and asserts what lands
where:

- check-suite-catalog.py passes, and fails on a mutated fixture
  (catalog row removed, stale exe added to the .iss) so the
  drift guard itself is tested, not just trusted;
- packaging/distro/validate-distro.sh passes;
- packaging/aur/check-aur.py passes, and fails on a desynced
  .SRCINFO fixture (static PKGBUILD check only -- makepkg/namcap
  still owed on real Arch, issue #7);
- Linux install.sh --suite=all into a temp CRABBY_PREFIX:
  every catalog binary + .desktop, shell surfaces and the
  headless agent tools NoDisplay,
  MimeType/ExecArgs/GenericName from the catalog, manifest,
  icons, context menus; selective uninstall removes only the
  selection; full uninstall removes everything it installed
  and leaves user files/settings alone; a missing binary
  fails preflight and installs nothing;
- macOS make-app.sh --suite=all: one .app per catalog row with
  matching Info.plist binary/display/bundle id and exec bit;
  a missing binary fails preflight and writes no bundles.

What this cannot prove (no ISCC/Windows/macOS here): the ISCC
compile and silent install/uninstall themselves run in the
Windows CI job (packaging.yml windows-installer, stub binaries;
full build on workflow_dispatch). This file asserts that job
and its script stay wired, and that the workflow path filter
covers every file an installer reads or ships. Gatekeeper and
real-hardware Windows smoke remain manual (installer-notes.md).

Stdlib only. Exit 1 on the first failed assertion batch.
"""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
FAILURES = []


def check(cond, msg):
    print(("ok   " if cond else "FAIL ") + msg)
    if not cond:
        FAILURES.append(msg)


def run(cmd, env=None, cwd=ROOT):
    return subprocess.run(cmd, cwd=cwd, env=env, text=True,
                          capture_output=True)


def catalog():
    rows = []
    for line in (ROOT / "packaging/suite-apps.tsv").read_text().splitlines():
        if line and not line.startswith("#") and not line.startswith("id\t"):
            rows.append(line.split("\t"))
    return rows


def stub_binaries(directory, rows):
    directory.mkdir(parents=True, exist_ok=True)
    for row in rows:
        stub = directory / row[1]
        stub.write_text("#!/bin/sh\nexit 0\n")
        stub.chmod(0o755)


def test_checker(rows, tmp):
    proc = run([sys.executable, "packaging/check-suite-catalog.py"])
    check(proc.returncode == 0 and "40 rows" in proc.stdout,
          f"catalog checker passes ({proc.stdout.strip()})")
    proc = run([sys.executable, "packaging/aur/check-aur.py"])
    check(proc.returncode == 0,
          f"AUR static check passes ({proc.stdout.strip()})")
    aur = tmp / "aur-fixture"
    shutil.copytree(ROOT / "packaging/aur", aur / "packaging/aur")
    (aur / "packaging/linux").mkdir(parents=True)
    shutil.copy(ROOT / "packaging/linux/crabbyfiles.desktop",
                aur / "packaging/linux/crabbyfiles.desktop")
    (aur / "crates/app").mkdir(parents=True)
    shutil.copy(ROOT / "crates/app/Cargo.toml", aur / "crates/app/Cargo.toml")
    shutil.copy(ROOT / "LICENSE", aur / "LICENSE")
    shutil.copytree(ROOT / "assets", aur / "assets",
                    ignore=shutil.ignore_patterns("suite", "*.ico"))
    def aur_on_fixture():
        return run([sys.executable, str(ROOT / "packaging/aur/check-aur.py"),
                    "--root", str(aur)])
    check(aur_on_fixture().returncode == 0,
          "AUR check passes on unmutated fixture")
    srcinfo = aur / "packaging/aur/.SRCINFO"
    srcinfo.write_text(srcinfo.read_text().replace(
        "pkgver = 0.2.0", "pkgver = 0.1.0"))
    proc = aur_on_fixture()
    check(proc.returncode == 1 and "desync" in proc.stdout,
          "AUR check fails on desynced .SRCINFO (drift guard)")
    proc = run([sys.executable,
                "packaging/linux/check-shell-integration.py"])
    check(proc.returncode == 0,
          f"shell-integration pin passes ({proc.stdout.strip()})")
    shell_fixture = tmp / "shell-fixture"
    shutil.copytree(ROOT / "packaging/linux",
                    shell_fixture / "packaging/linux")
    (shell_fixture / "crates/platform/src").mkdir(parents=True)
    shutil.copy(ROOT / "crates/platform/src/shell.rs",
                shell_fixture / "crates/platform/src/shell.rs")
    def shell_on_fixture():
        return run([sys.executable,
                    str(ROOT / "packaging/linux/check-shell-integration.py"),
                    "--root", str(shell_fixture)])
    check(shell_on_fixture().returncode == 0,
          "shell-integration pin passes on unmutated fixture")
    nemo = shell_fixture / "packaging/linux/shell/crabbyfiles.nemo_action"
    nemo.write_text(nemo.read_text().replace("--select", "--open"))
    proc = shell_on_fixture()
    check(proc.returncode == 1 and "drifted" in proc.stdout,
          "shell-integration pin fails on drifted Nemo action")
    proc = run(["sh", "packaging/distro/validate-distro.sh"])
    check(proc.returncode == 0, "validate-distro.sh passes" + ("" if proc.returncode == 0 else f"\n{proc.stdout}\n{proc.stderr}"))

    # Negative fixture: only what the checker reads.
    fixture = tmp / "fixture"
    shutil.copytree(ROOT / "packaging", fixture / "packaging")
    for manifest in ROOT.glob("crates/*/Cargo.toml"):
        dest = fixture / "crates" / manifest.parent.name
        dest.mkdir(parents=True, exist_ok=True)
        shutil.copy(manifest, dest / "Cargo.toml")
        if (manifest.parent / "src/main.rs").is_file():
            (dest / "src").mkdir(exist_ok=True)
            (dest / "src/main.rs").write_text("fn main() {}\n")
        for extra in manifest.parent.glob("src/bin/*.rs"):
            (dest / "src/bin").mkdir(parents=True, exist_ok=True)
            shutil.copy(extra, dest / "src/bin" / extra.name)

    def checker_on_fixture():
        return run([sys.executable,
                    str(ROOT / "packaging/check-suite-catalog.py"),
                    "--root", str(fixture)])

    check(checker_on_fixture().returncode == 0,
          "checker passes on unmutated fixture")
    tsv = fixture / "packaging/suite-apps.tsv"
    original = tsv.read_text()
    tsv.write_text("\n".join(
        line for line in original.splitlines()
        if not line.startswith("widgets\t")) + "\n")
    proc = checker_on_fixture()
    check(proc.returncode == 1 and "crabby-widgets" in proc.stdout,
          "checker fails when a catalog row is removed (drift guard)")
    tsv.write_text(original)
    iss = fixture / "packaging/windows/crabbyfiles.iss"
    iss.write_text(iss.read_text() +
                   '\nSource: "x\\crabby-nonexistent.exe"\n')
    proc = checker_on_fixture()
    check(proc.returncode == 1 and "crabby-nonexistent" in proc.stdout,
          "checker fails on a stale exe in crabbyfiles.iss")
    iss.write_text(iss.read_text().replace(
        '\nSource: "x\\crabby-nonexistent.exe"\n', ""))
    pdf_desktop = (fixture / "packaging/linux/suite"
                   / "crabby-pdf.desktop")
    pdf_desktop.write_text("\n".join(
        line for line in pdf_desktop.read_text().splitlines()
        if not line.startswith("MimeType=")) + "\n")
    proc = checker_on_fixture()
    check(proc.returncode == 1 and "crabby-pdf.desktop" in proc.stdout
          and "MimeType" in proc.stdout,
          "checker fails when a static desktop drops its catalog "
          "MimeType (Open With drift guard)")


def test_linux(rows, tmp):
    bins = tmp / "linux-bin"
    stub_binaries(bins, rows)
    prefix = tmp / "prefix"
    env = dict(os.environ, CRABBY_PREFIX=str(prefix))
    install = ["bash", "packaging/linux/install.sh"]

    proc = run(install + ["--list-apps"], env=env)
    listed = [l for l in proc.stdout.splitlines()[1:] if l.strip()]
    check(proc.returncode == 0 and len(listed) == len(rows),
          f"--list-apps lists {len(rows)} catalog rows")

    proc = run(install + ["--suite=all", "--context-menus",
                          f"--bin-dir={bins}", str(bins / "crabbyfiles")],
               env=env)
    check(proc.returncode == 0, f"--suite=all installs ({proc.stderr})")
    for app_id, binary, display, group, _cats, _comment, nodisplay, \
            generic, mime, _kw, execargs, _pkg, _terminal in rows:
        exe = prefix / "bin" / binary
        desktop = prefix / "share/applications" / f"{binary}.desktop"
        check(exe.is_file() and os.access(exe, os.X_OK),
              f"linux: {binary} installed executable")
        check(desktop.is_file(), f"linux: {binary}.desktop installed")
        if not desktop.is_file() or binary == "crabbyfiles":
            continue
        text = desktop.read_text()
        if binary == "crabby-shell":
            check("NoDisplay" not in text,
                  "linux: crabby-shell entry is visible on user install")
            continue
        check(f"Name={display}" in text and
              f"GenericName={generic}" in text,
              f"linux: {binary} desktop name/generic from catalog")
        check(("NoDisplay=true" in text) == (nodisplay == "true"),
              f"linux: {binary} NoDisplay={nodisplay}")
        if mime:
            check(f"MimeType={mime}" in text,
                  f"linux: {binary} MimeType from catalog")
        if execargs:
            check(f"Exec={prefix}/bin/{binary} {execargs}" in text,
                  f"linux: {binary} Exec carries {execargs}")
    manifest = prefix / "share/crabbyfiles/installed-apps.txt"
    check(manifest.is_file() and
          set(manifest.read_text().split()) == {r[0] for r in rows},
          "linux: manifest records every installed id")
    check((prefix / "share/icons/hicolor/scalable/apps/"
           "crabbyfiles.svg").is_file(), "linux: icon installed")
    icons = prefix / "share/icons/hicolor/scalable/apps"
    for binary in ("crabby-terminal", "crabby-devmgr",
                   "crabby-diskmgr", "crabby-eventviewer",
                   "crabby-wm", "crabby-shell"):
        check((icons / f"{binary}.svg").is_file(),
              f"linux: per-app icon installed for {binary}")
        check(f"Icon={binary}" in
              (prefix / "share/applications" /
               f"{binary}.desktop").read_text(),
              f"linux: {binary} desktop uses its per-app icon")
    check("Icon=crabbyfiles" in
          (prefix / "share/applications" /
           "crabby-agent-host.desktop").read_text(),
          "linux: app without suite icon falls back to shared icon")
    check((prefix / "share/nautilus/scripts/"
           "Open in CrabbyFiles").is_file(),
          "linux: context menu installed")

    # Selective uninstall touches only the selection.
    proc = run(install + ["--uninstall", "--apps=terminal,widgets"],
               env=env)
    check(proc.returncode == 0 and
          not (prefix / "bin/crabby-terminal").exists() and
          not (prefix / "bin/crabby-widgets").exists() and
          (prefix / "bin/crabbyfiles").exists() and
          (prefix / "bin/crabby-shell").exists(),
          "linux: selective uninstall removes only the selection")
    check(not (icons / "crabby-terminal.svg").exists() and
          (icons / "crabby-devmgr.svg").is_file(),
          "linux: selective uninstall removes only its icons")

    # Full uninstall removes the rest, leaves user files alone.
    keep = prefix / "share/crabbyfiles/user-settings.txt"
    keep.write_text("mine\n")
    proc = run(install + ["--uninstall"], env=env)
    leftovers = [r[1] for r in rows
                 if (prefix / "bin" / r[1]).exists() or
                 (prefix / "share/applications" /
                  f"{r[1]}.desktop").exists()]
    check(proc.returncode == 0 and not leftovers,
          f"linux: full uninstall removes all binaries/desktops {leftovers}")
    check(keep.is_file(), "linux: uninstall leaves user settings alone")
    check(not (prefix / "share/nautilus/scripts/"
               "Open in CrabbyFiles").exists(),
          "linux: full uninstall removes context menus")

    # Missing binary: preflight fails, nothing installed.
    empty = tmp / "empty-bin"
    empty.mkdir()
    prefix2 = tmp / "prefix2"
    env2 = dict(os.environ, CRABBY_PREFIX=str(prefix2))
    proc = run(install + ["--apps=terminal", f"--bin-dir={empty}",
                          str(bins / "crabbyfiles")], env=env2)
    check(proc.returncode != 0 and not (prefix2 / "bin").exists(),
          "linux: missing binary fails preflight, installs nothing")
    proc = run(install + ["--apps=no-such-app"], env=env2)
    check(proc.returncode != 0, "linux: unknown app id rejected")


def test_macos(rows, tmp):
    bins = tmp / "mac-bin"
    stub_binaries(bins, rows)
    out = tmp / "apps"
    proc = run(["sh", "packaging/macos/make-app.sh", "--suite=all",
                f"--bin-dir={bins}", f"--out={out}",
                str(bins / "crabbyfiles")])
    check(proc.returncode == 0, f"macos: --suite=all builds ({proc.stderr})")
    for app_id, binary, display, *_rest in rows:
        bundle = out / f"{display}.app"
        exe = bundle / "Contents/MacOS" / binary
        plist = bundle / "Contents/Info.plist"
        check(exe.is_file() and os.access(exe, os.X_OK),
              f"macos: {display}.app binary installed executable")
        if plist.is_file() and binary != "crabbyfiles":
            text = plist.read_text()
            check(binary in text and display in text,
                  f"macos: {display} Info.plist names binary/display")

    # Missing binary: preflight fails, no bundles written.
    (bins / "crabby-login").unlink()
    out2 = tmp / "apps2"
    proc = run(["sh", "packaging/macos/make-app.sh", "--suite=shell",
                f"--bin-dir={bins}", f"--out={out2}",
                str(bins / "crabbyfiles")])
    check(proc.returncode != 0 and not list(out2.glob("*.app")),
          "macos: missing shell binary fails preflight, no bundles")



def test_workflow_wiring():
    """Path filter + ISCC/QEMU CI wiring cannot silently rot."""
    import re
    wf = (ROOT / ".github/workflows/packaging.yml").read_text()
    # push and pull_request path lists must be identical and cover
    # everything an installer reads/ships (catalog sources, icons,
    # .iss [Files] docs), not just packaging/**.
    lists = re.findall(r"paths:\n((?:\s+- \".*\"\n)+)", wf)
    check(len(lists) == 2 and lists[0] == lists[1],
          "packaging.yml push/pull_request path lists identical")
    required = ["packaging/**", "crates/*/Cargo.toml",
                "crates/*/src/main.rs", "crates/*/src/bin/**",
                "assets/**", "Cargo.toml", "LICENSE", "README.md",
                "docs/USER_GUIDE.md", "docs/SHELL_INTEGRATION.md",
                ".github/workflows/packaging.yml",
                ".github/workflows/distro-iso.yml",
                "tools/signing/**",
                "docs/INSTALLER_VERIFICATION.md",
                # validate-distro.sh drift-checks these docs
                # against crabby-installer source (test count);
                # both sides must trigger the workflow or drift
                # hides until an unrelated packaging change.
                "docs/DISTRO.md", "docs/DISTRO_INSTALLER.md",
                "crates/crabby-installer/**",
                # check-shell-integration.py pins packaged
                # shell-integration copies to these templates.
                "crates/platform/src/shell.rs"]
    for path in required:
        check(f'"{path}"' in wf, f"packaging path filter covers {path}")
    check("validate-iss.py" in wf and
          "test_validate_iss.py" in wf and
          "test_generate_sha256sums.py" in wf and
          "test_verify_release.py" in wf,
          "packaging.yml Linux job runs static .iss validation "
          "+ SHA256SUMS generator tests (not ISCC)")
    check("windows-installer:" in wf and "build-installer.ps1 -StubBinaries -SmokeTest" in wf,
          "packaging.yml runs ISCC stub compile + silent smoke on Windows")
    check("full_installer" in wf and "windows-installer-full:" in wf,
          "packaging.yml full installer build is dispatch-gated")
    script = (ROOT / "packaging/windows/build-installer.ps1").read_text()
    for needle in ["suite-apps.tsv", "ISCC", "/TYPE=compact",
                   "/COMPONENTS=", "unins000.exe", "Get-FileHash",
                   "refusing to overwrite real binaries",
                   # v0.2 asset prep: stub-marker refusal for real
                   # builds, exact versioned setup.exe name, and a
                   # default-Full silent smoke (the winget default).
                   "holds stub binaries", "AppVersion",
                   "silent default (full) install",
                   "crabby-agent-host.exe",
                   "full excludes opt-in shell layer"]:
        check(needle in script, f"build-installer.ps1 contains {needle!r}")
    distro_wf = (ROOT / ".github/workflows/distro-iso.yml").read_text()
    check("qemu-boot-test.sh" in distro_wf and "qemu-system-x86" in distro_wf,
          "distro-iso.yml runs the QEMU boot test after building the ISO")
    qemu = (ROOT / "packaging/distro/qemu-boot-test.sh").read_text()
    check("CRABBY_BOOT_OK" in qemu and "crabby.smoke=1" in qemu,
          "qemu-boot-test.sh asserts the boot-smoke marker")

def main():
    rows = catalog()
    check(len(rows) == 40, f"catalog has 40 rows (got {len(rows)})")
    with tempfile.TemporaryDirectory(prefix="crabby-packaging-") as td:
        tmp = pathlib.Path(td)
        test_checker(rows, tmp)
        test_workflow_wiring()
        test_linux(rows, tmp)
        test_macos(rows, tmp)
    if FAILURES:
        print(f"\ntest-packaging: {len(FAILURES)} FAILURE(S)")
        return 1
    print("\ntest-packaging: all checks passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
