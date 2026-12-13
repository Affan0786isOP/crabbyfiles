# Windows installer notes

`crabbyfiles.iss` is an [Inno Setup](https://jrsoftware.org/isinfo.php)
script. It packages `crabbyfiles.exe` plus `crabby_shell.dll` — the
Explorer thumbnail-provider COM server, which must sit beside the exe
(in-proc COM servers cannot live in the main executable). The app has
no other runtime dependencies above Windows itself.

For a portable zip instead of the installer, use
`package-zip.ps1` (native Windows) or `package-zip.sh` (cross from
Linux): both build exe + DLL and write
`dist/crabbyfiles-<version>-windows-x64.zip` with the two binaries
side by side, plus README/docs.

## Build

1. Build both binaries:
   - Native: `cargo build --release -p crabbyfiles -p crabby-shell-dll`
     on Windows (MSVC or GNU toolchain), or
   - Cross from Linux:
     `cargo build --release --target x86_64-pc-windows-gnu -p crabbyfiles -p crabby-shell-dll`
     (output lands in `target/x86_64-pc-windows-gnu/release/`; adjust the
     `Source:` paths in the `.iss` or copy exe + DLL to `target\release\`).
2. Compile the installer: `ISCC.exe packaging\windows\crabbyfiles.iss`
   Output: `dist\crabbyfiles-<version>-setup.exe`.

## Choices baked into the script

- **Per-user install by default** (`PrivilegesRequired=lowest`, installs under
  `%LocalAppData%\Programs`), with an override dialog for all-users installs.
  No admin prompt for the common case.
- Start Menu entry always; desktop icon opt-in.
- Optional, opt-in, per-user folder context-menu entry
  ("Open with CrabbyFiles"). It does **not** replace Explorer as the
  default shell. The default folder handler and the full context-menu set
  are opt-in inside the app (Settings -> System) or via
  `crabbyfiles --register-shell`; see `docs/SHELL_INTEGRATION.md`.
  That code is type-checked but not yet runtime-tested on Windows.
- The DLL is installed beside the exe with `restartreplace`
  (Explorer may have it loaded during an upgrade), but handler
  registration is **not** done by the installer: it stays opt-in
  in the app (Settings -> System, toggle hidden if the DLL is
  missing) or via `regsvr32 crabby_shell.dll` (per-user, no
  admin). The preview handler object is still `E_NOTIMPL`; only
  thumbnails are implemented. See `docs/SHELL_INTEGRATION.md`.
- Uninstaller removes the app, the DLL, shortcuts, and the
  context-menu keys. User settings (`%AppData%`-style config)
  are left alone. Handler registry keys written by the app /
  regsvr32 are removed by turning the toggle off,
  `--unregister-shell`, or `regsvr32 /u` before uninstalling.

## Before shipping a public build

- [ ] Generate `crabbyfiles.ico` from `assets/icon.svg` (sizes 16–256) and
      set `SetupIconFile` + embed the icon in the exe resources.
- [ ] Code-sign the exe, `crabby_shell.dll`, and the installer (unsigned builds trigger SmartScreen).
- [ ] Decide the license and add `LicenseFile=` (currently undecided; the repo
      is private with no license).
- [ ] Test install/upgrade/uninstall on a clean Windows 10 and 11 VM.
- [ ] Verify the Win32 backend on real hardware (it currently compiles against
      the windows-gnu target; runtime verification is pending — see
      `docs/ARCHITECTURE.md`).
- [ ] Consider MSIX / Microsoft Store packaging as an alternative channel.
