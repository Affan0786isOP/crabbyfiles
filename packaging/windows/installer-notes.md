# Windows installer notes

`unify-explorer.iss` is an [Inno Setup](https://jrsoftware.org/isinfo.php)
script. It packages the single self-contained `unify-explorer.exe` — the app
has no runtime dependencies above Windows itself, so there is nothing else to
bundle.

## Build

1. Build the binary:
   - Native: `cargo build --release` on Windows (MSVC or GNU toolchain), or
   - Cross from Linux: `cargo build --release --target x86_64-pc-windows-gnu`
     (output lands in `target/x86_64-pc-windows-gnu/release/`; adjust the
     `Source:` path in the `.iss` or copy the exe to `target\release\`).
2. Compile the installer: `ISCC.exe packaging\windows\unify-explorer.iss`
   Output: `dist\unify-explorer-<version>-setup.exe`.

## Choices baked into the script

- **Per-user install by default** (`PrivilegesRequired=lowest`, installs under
  `%LocalAppData%\Programs`), with an override dialog for all-users installs.
  No admin prompt for the common case.
- Start Menu entry always; desktop icon opt-in.
- Optional, opt-in, per-user folder context-menu entry
  ("Open with Unify Explorer"). It does **not** replace Explorer as the
  default shell. The default folder handler and the full context-menu set
  are opt-in inside the app (Settings -> System) or via
  `unify-explorer --register-shell`; see `docs/SHELL_INTEGRATION.md`.
  That code is type-checked but not yet runtime-tested on Windows.
- Uninstaller removes the app, shortcuts, and the context-menu keys.
  User settings (`%AppData%`-style config) are left alone.

## Before shipping a public build

- [ ] Generate `unify-explorer.ico` from `assets/icon.svg` (sizes 16–256) and
      set `SetupIconFile` + embed the icon in the exe resources.
- [ ] Code-sign the exe and the installer (unsigned builds trigger SmartScreen).
- [ ] Decide the license and add `LicenseFile=` (currently undecided; the repo
      is private with no license).
- [ ] Test install/upgrade/uninstall on a clean Windows 10 and 11 VM.
- [ ] Verify the Win32 backend on real hardware (it currently compiles against
      the windows-gnu target; runtime verification is pending — see
      `docs/ARCHITECTURE.md`).
- [ ] Consider MSIX / Microsoft Store packaging as an alternative channel.
