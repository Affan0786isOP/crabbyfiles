# CrabbyFiles package derivation.
#
# Callable three ways:
#   nix build .#crabbyfiles                      (flake.nix at repo root)
#   pkgs.callPackage ./packaging/nix/package.nix { }
#   nix-build -E 'with import <nixpkgs> { }; callPackage ./packaging/nix/package.nix { }'
#
# The app is pure Rust on its own UI engine (no C, no UI frameworks);
# cryptographic primitives are the audited pure-Rust RustCrypto/dalek
# crates exact-pinned in Cargo.lock (ADR 0002). It is NOT
# zero-dependency — don't revive that claim in package descriptions.
# The only native library linked is libX11 (direct FFI in
# crates/platform); Vulkan is dlopen'd at runtime when present and
# the CPU renderer is the fallback.
{
  lib,
  rustPlatform,
  libx11,
  vulkan-loader,
  dejavu_fonts,
  liberation_ttf,
  makeWrapper,
  util-linux,
}:

rustPlatform.buildRustPackage {
  pname = "crabbyfiles";
  version = "0.2.0";

  # Whole workspace: the binary crate (crates/app) path-depends on
  # the other workspace crates. lib.cleanSource drops .git/target.
  src = lib.cleanSource ../..;

  # Vendors exactly the crates pinned in Cargo.lock (all crates.io,
  # checksums in the lockfile), so no cargoHash to maintain: bumping
  # a dependency only means committing the new Cargo.lock.
  cargoLock.lockFile = ../../Cargo.lock;

  # Virtual workspace root has no package of its own; build the app
  # binary, but run the full workspace test suite in checkPhase.
  cargoBuildFlags = [
    "--package"
    "crabbyfiles"
  ];
  cargoTestFlags = [ "--workspace" ];

  nativeBuildInputs = [ makeWrapper ];

  # The agent ttev test renices a real child process through the
  # task-manager facade, which shells out to `renice`
  # (util-linux). The sandbox PATH has coreutils (`sleep`) but
  # not util-linux, so without this the checkPhase fails with
  # "Could not run renice ... No such file or directory".
  nativeCheckInputs = [ util-linux ];

  buildInputs = [
    libx11
  ];

  # Undo-of-copy tests move files to a trash dir under $HOME; the
  # Nix sandbox HOME (/homeless-shelter) is unwritable. PDF text
  # tests need a real font; the sandbox has none, so point
  # XDG_DATA_DIRS at Liberation/DejaVu (found via system_font_dirs).
  preCheck = ''
    export HOME=$TMPDIR
    export XDG_DATA_DIRS=${liberation_ttf}/share:${dejavu_fonts}/share
  '';

  postInstall = ''
    # Desktop entry + hicolor icons, same files the AUR package and
    # packaging/linux/install.sh ship (single source of truth).
    install -Dm644 packaging/linux/crabbyfiles.desktop \
      $out/share/applications/crabbyfiles.desktop
    install -Dm644 assets/icon.svg \
      $out/share/icons/hicolor/scalable/apps/crabbyfiles.svg
    for size in 16 24 32 48 64 128 256 512; do
      install -Dm644 assets/icons/crabbyfiles-$size.png \
        $out/share/icons/hicolor/''${size}x''${size}/apps/crabbyfiles.png
    done
    install -Dm644 LICENSE $out/share/licenses/crabbyfiles/LICENSE

    # Runtime discovery on Nix/NixOS, where /usr/share/fonts and the
    # usual library paths don't exist:
    # - Vulkan is dlopen'd (libvulkan.so.1); put the loader on the
    #   library path so GPU compositing can find it (CPU fallback
    #   still applies when no driver/ICD is present).
    # - Fonts are found via system_font_dirs(), which reads
    #   XDG_DATA_DIRS; append DejaVu as a last resort so text always
    #   renders even with no system fonts installed. System/profile
    #   fonts (Noto etc.) still win: they come earlier in the path.
    # - Task Manager set_priority shells out to `renice`
    #   (util-linux); suffix it onto PATH so the verb works even
    #   when the user profile does not provide it.
    wrapProgram $out/bin/crabbyfiles \
      --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ vulkan-loader ]} \
      --suffix XDG_DATA_DIRS : ${dejavu_fonts}/share \
      --suffix PATH : ${lib.makeBinPath [ util-linux ]}
  '';

  meta = {
    description = "Cross-platform file explorer in pure Rust with its own UI engine";
    homepage = "https://crabbyfiles.com";
    license = lib.licenses.mit;
    mainProgram = "crabbyfiles";
    # Linux only in this derivation (X11/XWayland session). Windows
    # and macOS use their own packaging under packaging/.
    platforms = lib.platforms.linux;
  };
}
