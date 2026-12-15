# Windows installer notes

`crabbyfiles.iss` is an [Inno Setup](https://jrsoftware.org/isinfo.php)
script. It packages CrabbyFiles core (`crabbyfiles.exe` plus
`crabby_shell.dll` — the Explorer thumbnail-provider COM server, which
must sit beside the exe; in-proc COM servers cannot live in the main
executable) and, as selectable components, the Crabby suite apps and
system tools listed in `packaging/suite-apps.tsv` (the single catalog
every platform installer reads or is checked against;
`packaging/check-suite-catalog.py` verifies this script against it).
The apps have no other runtime dependencies above Windows itself.

For a portable zip instead of the installer, use
`package-zip.ps1` (native Windows) or `package-zip.sh` (cross from
Linux): both are core-only (no suite apps yet), build exe + DLL and write
`dist/crabbyfiles-<version>-windows-x64.zip` with the two binaries
side by side, plus LICENSE, README, and docs. Both scripts print
the zip's SHA-256 in `SHA256SUMS.txt` format; every published
release asset must have a matching line in the release
`SHA256SUMS.txt`.

## Build

1. Build every suite binary (the exact `-p` list is in the `.iss`
   header; `cargo build --release` in the workspace root also works):
   - Native on Windows (MSVC or GNU toolchain), or
   - Cross from Linux with `--target x86_64-pc-windows-gnu`
     (output lands in `target/x86_64-pc-windows-gnu/release/`; adjust the
     `Source:` paths in the `.iss` or copy the exes + DLL to
     `target\release\`).
   ISCC compiles every `[Files]` entry into the installer even if its
   component is deselected at install time, so a missing optional exe
   fails the installer build, and "CrabbyFiles only" saves installed
   disk space, not download size. Splitting suite apps into separate
   downloads is future work if installer size becomes a problem.
2. Run `python3 packaging/check-suite-catalog.py`, then compile:
   `ISCC.exe packaging\windows\crabbyfiles.iss`
   Output: `dist\crabbyfiles-<version>-setup.exe`.

## Choices baked into the script

- **Per-user install by default** (`PrivilegesRequired=lowest`, installs under
  `%LocalAppData%\Programs`), with an override dialog for all-users installs.
  No admin prompt for the common case.
- **Component selection** (`[Types]`/`[Components]`): *Full* (default)
  = core + everyday suite apps (`apps\*`) + system tools (`tools\*`);
  *Compact* = CrabbyFiles core only; *Custom* = tick individual apps.
  Core is `Flags: fixed` and always installs. The Crabby Shell layer
  (`shell` component) is in no type and unchecked by default: installing
  it registers no autostart and never replaces the Windows shell.
  `AppId`, install dir and Start Menu group stay `CrabbyFiles` so
  existing installs upgrade in place; each selected app gets its own
  Start Menu entry in that group. Per-app icons are not embedded in
  the suite exes yet (same TODO as the core exe icon), so shortcuts
  show each exe's default icon until that lands.
- Desktop icon opt-in (core only).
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
- Upgrading with fewer components selected than last time: Inno does
  not delete deselected components' files, so `[Code]` in the `.iss`
  sweeps the known suite exe names + their Start Menu shortcuts for
  any component not selected in the new install. User files and
  settings are not touched.
- Uninstaller removes every installed component's exe, the DLL,
  shortcuts, and the context-menu keys (`[UninstallDelete]` only sweeps
  the then-empty `docs`/`{app}` directories), and first runs
  `crabbyfiles.exe --unregister-shell` (`[UninstallRun]`,
  hidden, skipped if the exe is already gone) so opt-in shell
  registration written by the app (default folder handler,
  context menus, thumbnail COM CLSID) does not point at deleted
  binaries. Caveat: registration is per-user (HKCU), so an
  all-users install uninstalled from a different admin account
  cannot clean the original user's keys; that user can run
  `--unregister-shell` / `regsvr32 /u crabby_shell.dll` manually.
  User settings (`%AppData%`-style config) are left alone.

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

- [ ] Code-sign every suite exe, `crabby_shell.dll`, and the installer
      (blocked on Roshan's signing spend decision; still unsigned).
- [ ] Embed `crabbyfiles.ico` in the exe resources, and per-app icons
      in the suite exes.
- [ ] Test install/upgrade/uninstall on a clean Windows 10 and 11 VM,
      including Full/Compact/Custom, deselect-on-upgrade cleanup, and
      the silent `/TYPE` + `/COMPONENTS` switches below (the `.iss` has
      not been compiled with ISCC in the Linux VM; first compile
      happens on Windows/CI).
- [ ] Consider MSIX / Microsoft Store packaging as an alternative channel.

## Silent install / uninstall (winget-ready)

```bat
:: Full: core + suite apps + tools (shell layer NOT included)
crabbyfiles-<version>-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
:: CrabbyFiles core only
crabbyfiles-<version>-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /TYPE=compact
:: Exactly these components (include parent groups; core is fixed).
:: Add "shell" for the opt-in Crabby Shell layer.
crabbyfiles-<version>-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /COMPONENTS="core,apps,apps\terminal,tools,tools\task-manager"
"%LocalAppData%\Programs\CrabbyFiles\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

Per-user by default (no admin); `/CURRENTUSER` / `/ALLUSERS`
force the scope (`PrivilegesRequiredOverridesAllowed=dialog
commandline`), `/DIR="C:\path"` overrides the install dir, and
optional tasks are `/TASKS="desktopicon,folderassoc"` (both
unchecked by default, including in silent installs; the shell
component likewise never installs unless named in `/COMPONENTS`).
Component names are the catalog ids from `packaging/suite-apps.tsv`
under `apps\` / `tools\`. The
post-install launch is `skipifsilent`, so silent installs never
open the app. These are the switches winget/Scoop/Chocolatey
manifests should use; the winget manifest plan and its blockers
(no published `setup.exe` release asset or hash yet; signing
preferred but not a winget requirement) are in `winget/README.md`.
