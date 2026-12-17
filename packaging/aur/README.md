# AUR package (static audit, issue #7)

`PKGBUILD` + `.SRCINFO` for the `crabbyfiles` AUR package: builds
only the Explorer binary (`cargo build --release --locked
--offline -p crabbyfiles` after `cargo fetch --locked` in
`prepare()`), installs it to `/usr/bin` with the desktop file,
hicolor icons (scalable + 16–512 PNG), and the MIT license.

Dependency shape, verified against the source: `libx11` is a
direct link (`#[link(name = "X11")]` in `crates/platform`), so it
is a hard `depends`; Vulkan is `dlopen`'d with a CPU-renderer
fallback, so `vulkan-icd-loader` stays an `optdepends` alongside
the font packages. No other native libraries are linked (pure
Rust, audited crates; see `docs/DEPENDENCY_AUDIT.md`).

## What is checked without Arch

`python3 packaging/aur/check-aur.py` (also run by
`packaging/test-packaging.py` and the Packaging workflow) fails on
PKGBUILD/.SRCINFO desync, pkgver drift from `crates/app`, a source
tag that does not match pkgver, missing installed files, wrong
install modes/destinations, and dependency/option regressions
(`!debug`, `!lto`).

## Still owed on real Arch

This is **not** makepkg/namcap proof — no Arch tooling exists on
the dev VM or CI. Before any AUR submission, on Arch:

```sh
cd packaging/aur
makepkg --printsrcinfo > .SRCINFO   # confirm no diff
namcap PKGBUILD
makepkg -si                          # ideally a clean chroot
namcap crabbyfiles-*.pkg.tar.zst
```

Note the v0.2.0 tag must exist before the git source can build;
the changelog records it as not yet tagged/published. `arch` is
`x86_64` only until an aarch64 build is verified on hardware.
