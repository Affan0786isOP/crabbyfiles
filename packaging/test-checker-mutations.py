#!/usr/bin/env python3
"""Seeded false-green mutations for the static checkers.

Each mutation is a drift that once passed its checker on an
unmodified base (proof/depth round 25, slice b: 14/14 false-green
pre-fix). The harness builds a minimal fixture tree per checker,
asserts the unmutated fixture passes, applies one mutation, and
asserts the checker now fails. Exit 1 if any mutation is still
false-green or any clean fixture fails.

Not yet wired into packaging/test-packaging.py (parallel slice
owned that file when this landed); run directly:
    python3 packaging/test-checker-mutations.py [repo-root]
"""
import shutil, subprocess, sys, tempfile
from pathlib import Path

ROOT = Path(sys.argv[1] if len(sys.argv) > 1
            else Path(__file__).resolve().parent.parent).resolve()

def run(checker, fixture):
    p = subprocess.run([sys.executable, str(ROOT / checker), "--root", str(fixture)],
                       capture_output=True, text=True)
    return p.returncode, (p.stdout + p.stderr).strip().splitlines()[-1:] 

def edit(path, old, new, count=1):
    t = path.read_text()
    assert old in t, f"{path}: {old!r} not found"
    path.write_text(t.replace(old, new, count))

APP = "android/app/src/main/java/com/crabbyfiles/app"

def android_fixture(tmp):
    fx = tmp / "android"; shutil.copytree(ROOT / "android", fx / "android")
    (fx / "crates/core/src").mkdir(parents=True)
    shutil.copy(ROOT / "crates/core/src/nearby.rs", fx / "crates/core/src/nearby.rs")
    (fx / "crates/crabby-nearby-jni/src").mkdir(parents=True)
    for n in ["Cargo.toml", "src/lib.rs"]:
        shutil.copy(ROOT / "crates/crabby-nearby-jni" / n, fx / "crates/crabby-nearby-jni" / n)
    return fx

def examples_fixture(tmp):
    fx = tmp / "examples"; shutil.copytree(ROOT / "examples", fx / "examples")
    (fx / "crates/ui/src").mkdir(parents=True)
    for n in ["plugin.rs", "plugin_wasm.rs"]:
        shutil.copy(ROOT / "crates/ui/src" / n, fx / "crates/ui/src" / n)
    (fx / "docs").mkdir(); shutil.copy(ROOT / "docs/PLUGINS.md", fx / "docs/PLUGINS.md")
    return fx

def deps_fixture(tmp):
    fx = tmp / "deps"
    for rel in ("Cargo.lock", "crates/tls-rustls/Cargo.lock",
                ".github/workflows/ci.yml", "docs/DEPENDENCY_AUDIT.md"):
        d = fx / rel; d.parent.mkdir(parents=True, exist_ok=True); shutil.copy(ROOT / rel, d)
    return fx

def workspace_fixture(tmp):
    fx = tmp / "ws"; fx.mkdir()
    shutil.copy(ROOT / "Cargo.toml", fx / "Cargo.toml")
    for crate in sorted((ROOT / "crates").iterdir()):
        if crate.is_dir():
            (fx / "crates" / crate.name).mkdir(parents=True)
            if (crate / "Cargo.toml").exists():
                shutil.copy(crate / "Cargo.toml", fx / "crates" / crate.name / "Cargo.toml")
    # excluded non-crates paths, if any, recreated empty
    import tomllib
    ws = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]
    for rel in ws.get("exclude", []):
        (fx / rel).mkdir(parents=True, exist_ok=True)
    return fx

def brand_fixture(tmp):
    fx = tmp / "brand"; shutil.copytree(ROOT / "brand", fx / "brand"); return fx

def icons_fixture(tmp):
    fx = tmp / "icons"; shutil.copytree(ROOT / "assets", fx / "assets")
    (fx / "crates/crabby-suite-ui/src").mkdir(parents=True)
    shutil.copy(ROOT / "crates/crabby-suite-ui/src/icons.rs",
                fx / "crates/crabby-suite-ui/src/icons.rs")
    return fx

MUTATIONS = []
def mut(name, checker, builder):
    def deco(fn): MUTATIONS.append((name, checker, builder, fn)); return fn
    return deco

@mut("A1 noise prologue drift masked by doc comment", "android/check-android.py", android_fixture)
def _(fx):
    # actual literal drifts; correct string remains in the header doc comment
    edit(fx / APP / "Noise.kt", 'mixHash("crabby-nearby-v3-spake2-ristretto255"',
         'mixHash("crabby-nearby-v3-spake2-ristretto999"')

@mut("A2 JNI export loses #[no_mangle]", "android/check-android.py", android_fixture)
def _(fx):
    edit(fx / "crates/crabby-nearby-jni/src/lib.rs",
         "#[no_mangle]\npub unsafe extern \"system\" fn Java_com_crabbyfiles_app_NativePake_nativeClose",
         "pub unsafe extern \"system\" fn Java_com_crabbyfiles_app_NativePake_nativeClose")

@mut("A3 manifest uses-permission-sdk-23 CAMERA", "android/check-android.py", android_fixture)
def _(fx):
    edit(fx / "android/app/src/main/AndroidManifest.xml",
         '<uses-permission android:name="android.permission.INTERNET" />',
         '<uses-permission android:name="android.permission.INTERNET" />\n'
         '    <uses-permission-sdk-23 android:name="android.permission.CAMERA" />')

@mut("A4 manifest SEND share intent removed", "android/check-android.py", android_fixture)
def _(fx):
    edit(fx / "android/app/src/main/AndroidManifest.xml",
         'android:name="android.intent.action.SEND"',
         'android:name="android.intent.action.SEND_REMOVED"')

@mut("A5 gradle second dependencies block adds dep", "android/check-android.py", android_fixture)
def _(fx):
    p = fx / "android/app/build.gradle.kts"
    p.write_text(p.read_text() + '\ndependencies {\n    "implementation"("evil:evil:1.0")\n}\n')

@mut("A6 discovery reader TXT key fp->xx", "android/check-android.py", android_fixture)
def _(fx):
    edit(fx / APP / "Discovery.kt", 'fingerprint = attr("fp")', 'fingerprint = attr("xx")')

@mut("E1 example command export loses #[no_mangle]", "examples/check-examples.py", examples_fixture)
def _(fx):
    edit(fx / "examples/hello-plugin/src/lib.rs",
         '#[no_mangle]\npub extern "C" fn command_count_folder',
         'pub extern "C" fn command_count_folder')

@mut("E2 wasm_import_module drift masked by comment", "examples/check-examples.py", examples_fixture)
def _(fx):
    edit(fx / "examples/hello-plugin/src/lib.rs",
         '#[link(wasm_import_module = "crabby")]',
         '// wasm_import_module = "crabby"\n#[link(wasm_import_module = "evil")]')

@mut("E3 Capability::parse swaps fs.read", "examples/check-examples.py", examples_fixture)
def _(fx):
    edit(fx / "crates/ui/src/plugin.rs",
         '"fs.read" => Capability::FsRead,', '"fs.read" => Capability::FsWrite,')

@mut("E4 example notify import arity drift", "examples/check-examples.py", examples_fixture)
def _(fx):
    edit(fx / "examples/hello-plugin/src/lib.rs",
         "fn notify(title_ptr: *const u8, title_len: usize, body_ptr: *const u8, body_len: usize)",
         "fn notify(title_ptr: *const u8, title_len: usize, body_ptr: *const u8)")

@mut("D1 ci allowlist mutated after block (allow.add)", "packaging/check-dependencies.py", deps_fixture)
def _(fx):
    p = fx / ".github/workflows/ci.yml"; t = p.read_text()
    marker = "          allow = {\n"
    assert marker in t
    # insert mutation right after the first block's closing brace line
    lines = t.splitlines(keepends=True)
    start = next(i for i, l in enumerate(lines) if "allow = {" in l)
    end = next(i for i in range(start, len(lines)) if lines[i].strip() == "}")
    lines.insert(end + 1, '          allow.add(("evil", "9.9.9"))\n')
    p.write_text("".join(lines))

@mut("W1 member dep from alternate registry", "packaging/check-workspace.py", workspace_fixture)
def _(fx):
    p = fx / "crates/app/Cargo.toml"
    p.write_text(p.read_text() + '\n[dependencies.evil]\nversion = "1"\nregistry = "evil-registry"\n')

@mut("B1 brand SVG relative external image href", "brand/check-brand.py", brand_fixture)
def _(fx):
    p = next((fx / "brand").rglob("*lockup*.svg"))
    edit(p, "</svg>", '<image href="other.png"/></svg>')

@mut("I1 icons 512 PNG truncated after IHDR", "assets/check-icons.py", icons_fixture)
def _(fx):
    p = fx / "assets/icons/crabbyfiles-512.png"
    p.write_bytes(p.read_bytes()[:33])

def main():
    false_green = caught = 0
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        # unmutated fixtures must pass
        seen = {}
        for name, checker, builder, fn in MUTATIONS:
            if builder.__name__ not in seen:
                d = tmp / f"clean-{builder.__name__}"; d.mkdir()
                fx = builder(d)
                rc, last = run(checker, fx)
                print(f"clean {checker}: rc={rc} {last}")
                seen[builder.__name__] = rc
            d = tmp / f"mut-{len(name)}-{abs(hash(name)) % 99999}"; d.mkdir()
            fx = builder(d); fn(fx)
            rc, last = run(checker, fx)
            if rc == 0:
                false_green += 1; print(f"FALSE-GREEN {name}: rc=0 {last}")
            else:
                caught += 1; print(f"caught      {name}: rc={rc} {last}")
    print(f"mutations: {false_green} false-green, {caught} caught, {len(MUTATIONS)} total")
    clean_ok = all(rc == 0 for rc in seen.values())
    return 0 if false_green == 0 and clean_ok else 1

if __name__ == "__main__":
    sys.exit(main())
