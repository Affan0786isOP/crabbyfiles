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
side by side, plus LICENSE, README, and docs. Both scripts print
the zip's SHA-256 in `SHA256SUMS.txt` format; every published
release asset must have a matching line in the release
`SHA256SUMS.txt`.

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
  The app itself is runtime-tested on real Windows 11 hardware;
  shell-integration registration still needs a confirmation pass.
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

## Signing, SmartScreen, and checksums (current status)

Builds are **unsigned**: no Authenticode certificate yet, so
SmartScreen will show "Windows protected your PC" for the
installer and the portable exe. Release notes must say so plainly
and tell users to verify before choosing "More info → Run anyway":

```powershell
Get-FileHash .\crabbyfiles-windows-x86_64.zip -Algorithm SHA256
```

The hash must match that file's line in `SHA256SUMS.txt` on the
same GitHub release. A mismatch means re-download from
github.com/crabbyfiles/crabbyfiles/releases, never run it.
Checksums prove the file is the one we published; they are not a
substitute for code signing, which remains the fix for
SmartScreen (options under evaluation: Azure Trusted Signing,
SignPath for open source, or a traditional OV/EV certificate).

License is MIT: `LicenseFile=` points at the repo `LICENSE`, and
the installer and portable zip both ship a copy.
`assets/icons/crabbyfiles.ico` (16–256, PNG entries generated
from the icon PNGs) is set as `SetupIconFile`; embedding the icon
in the exe's own resources is still TODO.

## Before shipping a public build

- [ ] Code-sign the exe, `crabby_shell.dll`, and the installer.
- [ ] Embed `crabbyfiles.ico` in the exe resources.
- [ ] Test install/upgrade/uninstall on a clean Windows 10 and 11 VM
      (the `.iss` has not been compiled with ISCC in the Linux VM;
      first compile happens on Windows/CI).
- [ ] Consider MSIX / Microsoft Store packaging as an alternative channel.

## Silent install (winget-ready)
Inno Setup supports silent install: `crabbyfiles-<version>-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART`
Per-user by default (no admin). Optional tasks: `/TASKS="desktopicon,folderassoc"`.
This is the switch winget/Scoop/Chocolatey manifests should use once a signed installer is published in a release.

## CI build + test
CI (test-windows job) compiles this script with ISCC, silent-installs
to a temp dir with /TASKS=folderassoc, verifies exe/DLL/uninstaller,
all three context-menu keys and the Start Menu shortcut, then
silent-uninstalls and verifies exe + context menu are gone. The
installer is uploaded as the `crabbyfiles-windows-installer`
artifact. User docs: docs/WINDOWS_INSTALLER.md. Draft winget
manifests: packaging/windows/winget/ (fill real SHA256 at release).
