# Packaging

How CrabbyFiles is packaged per platform, and how to install each
build. CrabbyFiles is pure Rust on its own UI engine — no C, no UI
frameworks — with audited pure-Rust crypto crates exact-pinned in
`Cargo.lock` (ADR 0002, `docs/DEPENDENCY_AUDIT.md`). It is not
zero-dependency; don't revive that claim in package descriptions.

| Platform | Recipe | Status |
|---|---|---|
| Arch Linux (AUR) | `packaging/aur/PKGBUILD` + `.SRCINFO` | Ready to submit; not yet on the AUR (see below) |
| Linux (per-user) | `packaging/linux/install.sh` | Working |
| Windows | `packaging/windows/crabbyfiles.iss` (Inno Setup) | Working, unsigned |
| macOS | `packaging/macos/make-app.sh` | Working, unsigned/unnotarized |

Distro ladder and gates: `docs/ROADMAP.md` Phase 3
(AUR → Nix → Fedora COPR → Debian → Flatpak).

## Arch Linux / AUR

The source package is `crabbyfiles` (a `-bin` package may follow;
see ROADMAP). It builds from the tagged GitHub release
(`git+https://github.com/crabbyfiles/crabbyfiles.git#tag=v$pkgver`),
with `cargo fetch --locked` in `prepare()` and
`cargo build --release --locked --offline` in `build()`, so the
exact-pinned crates in `Cargo.lock` are what gets compiled.
Runtime deps are just `libx11` + `hicolor-icon-theme`; Vulkan
(`vulkan-icd-loader`) and fonts (`ttf-dejavu`, `noto-fonts`,
`noto-fonts-cjk`) are optdepends — the CPU renderer and any system
font under `/usr/share/fonts` work without them.

Once submitted, users install with any AUR helper, e.g.:

```bash
yay -S crabbyfiles        # or: paru -S crabbyfiles
```

Until then, build the same recipe locally on Arch:

```bash
git clone https://github.com/crabbyfiles/crabbyfiles.git
cd crabbyfiles/packaging/aur
makepkg -si
```

### Submitting / updating the AUR package

No AUR account or AUR SSH key exists yet, and creating one is a
human step (the AUR requires an account with an SSH public key
registered at <https://aur.archlinux.org>). Once that exists:

```bash
# 1. Register the SSH key on the AUR account, then clone the
#    (empty, first-push-creates-it) package repo:
git clone ssh://aur@aur.archlinux.org/crabbyfiles.git aur-crabbyfiles
cd aur-crabbyfiles

# 2. Copy the recipe in and regenerate metadata on an Arch box:
cp /path/to/crabbyfiles/packaging/aur/{PKGBUILD,.SRCINFO} .
makepkg --printsrcinfo > .SRCINFO   # must match PKGBUILD exactly
makepkg -si                          # full local build + install test
namcap PKGBUILD *.pkg.tar.zst        # lint recipe and package

# 3. Publish:
git add PKGBUILD .SRCINFO
git commit -m "Initial import: crabbyfiles 0.1.1-1"
git push
```

Per-release update: bump `pkgver` in `packaging/aur/PKGBUILD`
(reset `pkgrel=1`), regenerate `.SRCINFO` with
`makepkg --printsrcinfo`, test with `makepkg -si` + `namcap`, copy
both files to the AUR repo, commit, push. The tag `v$pkgver` must
exist on GitHub before pushing the AUR update, or user builds will
fail to fetch the source.

Note on versions: `pkgver=0.1.1` pins the latest tagged release.
The audited-crypto migration (ADR 0002 step 1) landed after that
tag, so the first AUR update after the next release tag is the one
whose source actually contains the RustCrypto/dalek primitives;
until then the package description deliberately only claims
"pure Rust with its own UI engine", which is true of both.

## Linux (per-user, any distro)

```bash
cargo build --release
packaging/linux/install.sh            # ~/.local, no sudo
packaging/linux/install.sh --context-menus   # + Nautilus/Dolphin/Nemo entries
packaging/linux/install.sh --uninstall
```

Installs the binary, `crabbyfiles.desktop`, and hicolor icons.
Needs an X11 session (or XWayland; native Wayland is in progress)
and a system font (DejaVu/Noto).

## Windows / macOS

Windows: Inno Setup script in `packaging/windows/` (see
`installer-notes.md` there); builds are unsigned, SmartScreen will
warn. macOS: `packaging/macos/make-app.sh` builds the unsigned
`.app`; see `packaging/macos/INSTALL-MACOS.md`. Release zips for
all three OSes are on GitHub Releases.
