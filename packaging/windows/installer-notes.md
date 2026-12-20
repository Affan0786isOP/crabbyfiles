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
   `pwsh packaging/windows/build-installer.ps1` (locates ISCC,
   preflights every catalog exe + DLL, prints the SHA-256), or
   directly `ISCC.exe packaging\windows\crabbyfiles.iss`.
   Output: `dist\crabbyfiles-<version>-setup.exe`. The direct
   ISCC route refuses (preprocessor `#ifexist`/`#error` in the
   `.iss`) while `target\release\.crabby-stub-binaries` exists,
   so stub binaries left by a CI-style stub build cannot be
   compiled into a publishable-looking installer by accident;
   only `build-installer.ps1 -StubBinaries` passes the
   `AllowStubBinaries` define that lifts the guard. The
   installer requires Windows 10 1809 / build 17763 or newer
   (`MinVersion=10.0.17763`) and its welcome page states the
   build is unsigned.

CI (`.github/workflows/packaging.yml`): the `windows-installer`
job compiles the `.iss` with ISCC against stub binaries (a copied
`where.exe` per catalog row) and silent install/reinstall/
uninstall-smokes Compact, named components, the
deselect-on-upgrade sweep, and uninstall on every packaging-path
change. That proves the script compiles and the silent switches
work; it does not prove the real binaries work. The full
release-binary build + real installer compile is the manual
`workflow_dispatch` run with `full_installer=true`, which uploads
the unsigned `setup.exe` as a 7-day artifact (publishing it is
still a human release step).

## Choices baked into the script

- **Per-user install by default** (`PrivilegesRequired=lowest`, installs under
  `%LocalAppData%\Programs`), with an override dialog for all-users installs.
  No admin prompt for the common case.
- **Component selection** (`[Types]`/`[Components]`): *Full* (default)
  = core + 15 everyday suite apps (`apps\*`) + 15 system tools
  (`tools\*`, including the headless `crabby-agent` CLI and
  `crabby-agent-mcp` MCP server: `nodisplay` rows, so no Start
  Menu shortcuts); *Compact* = CrabbyFiles core only; *Custom* = tick
  individual apps. Core is `Flags: fixed` and always installs. The
  Crabby Shell layer is the single `shell` component, in no type and
  unchecked by default: it bundles `crabby-shell.exe` plus its eight
  surfaces (`crabby-launcher`, `-notifications`, `-quicksettings`,
  `-search`, `-widgets`, `-wm`, `-lock`, `-login`; `nodisplay` in the
  catalog, so no Start Menu shortcuts for them — the lock/login
  exes are previews, not a secure session lock/greeter). Installing
  it registers no autostart and never replaces the Windows shell.
  Unlike Linux/macOS (`--apps=<id>` per surface), Windows selection
  of the shell layer is all-or-nothing by design.
  `AppId`, install dir and Start Menu group stay `CrabbyFiles` so
  existing installs upgrade in place; each selected app gets its own
  Start Menu entry in that group. Per-app icons are not embedded in
  the suite exes yet (same TODO as the core exe icon), so shortcuts
  show each exe's default icon until that lands.
- Desktop icon opt-in (core only).
- Optional, opt-in, per-user file associations (`fileassoc` task,
  unchecked by default): each selected suite app is listed in
  Explorer "Open with" (OpenWithProgids) and Settings > Default
  apps (Capabilities registration) for the file types / URL
  schemes its catalog row claims. It never changes an existing
  default handler; uninstall removes the registrations.
- Optional, opt-in, per-user folder context-menu entry
  ("Open with CrabbyFiles"). It does **not** replace Explorer as the
  default shell. The default folder handler and the full context-menu set
  are opt-in inside the app (Settings -> System) or via
  `crabbyfiles --register-shell`; see `docs/SHELL_INTEGRATION.md`.
  The app has not yet been run on real Windows hardware by us:
  Windows evidence so far is CI (stub-binary installer smoke
  and hosted-runner builds), so real Windows 10/11 install,
  launch, and shell-integration registration all still need a
  confirmation pass (see the blockers list below).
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
Get-FileHash .\crabbyfiles-0.2.0-windows-x64.zip -Algorithm SHA256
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

## Before shipping a public build (exact remaining blockers)

Static/functional coverage that exists today, all on Linux:
`packaging/check-suite-catalog.py` (catalog <-> crates <-> this
script, incl. component/file/icon/sweep per row, Types/flags,
build list, version strings),
`packaging/windows/validate-iss.py` (this script's structure,
[Setup] identity/version/scope, referenced repo files existing,
build outputs matching the catalog, Types/Components/Tasks
cross-references, flag spelling, HKCU-only registry, [Code]
sweep targets, silent-install contract; `--require-binaries`
after building the suite) with mutation tests in
`packaging/windows/test_validate_iss.py`, and
`packaging/test-packaging.py` (temp-prefix Linux
install/uninstall, macOS bundles, checker negative tests), all
in CI (`.github/workflows/packaging.yml`). Release hashes are
generated, not hand-copied:
`tools/signing/generate-sha256sums.py --dir dist` (see
`docs/INSTALLER_VERIFICATION.md` for the full proof ladder).
None of that compiles or runs the Windows installer. Still open,
in dependency order:

- [ ] **ISCC compile**: wired in CI (stub compile + silent smoke
      per packaging change; full build on manual dispatch, see
      Build above). Still open until a green `windows-installer`
      run is observed on GitHub and a full-build artifact exists;
      a local Linux VM cannot compile it.
- [ ] **Real Windows smoke**: the CI silent smoke covers
      Compact/named-components/sweep/uninstall with stub (and,
      on dispatch, real) binaries on a hosted runner. Still owed:
      install/upgrade/uninstall on clean Windows 10 and 11
      hardware/VMs, Full/Custom wizard flows, the opt-in `shell`
      component Start Menu shape, per-user vs all-users scope,
      and `/TASKS` switches.
- [ ] **Publish `setup.exe`**: no `crabbyfiles-<version>-setup.exe`
      release asset (or its `SHA256SUMS.txt` line) exists yet;
      that asset + hash are what unblock the winget manifest
      (`winget/README.md`). Do not fabricate either.
- [ ] **Code signing**: sign every suite exe, `crabby_shell.dll`,
      and the installer. Blocked on Roshan's spend decision
      (Azure Trusted Signing ~$9.99/mo not approved; SignPath
      declined for now, grow-first/reapply). Still unsigned;
      SmartScreen will warn. See `docs/SIGNING.md`.
- [ ] Embed `crabbyfiles.ico` in the exe resources, and per-app icons
      in the suite exes.
- [ ] Consider MSIX / Microsoft Store packaging as an alternative channel.

## Silent install / uninstall (winget-ready)

```bat
:: Full: core + suite apps + tools (shell layer NOT included)
crabbyfiles-<version>-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
:: CrabbyFiles core only
crabbyfiles-<version>-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /TYPE=compact
:: Exactly these components (include parent groups; core is fixed).
:: Add "shell" for the opt-in Crabby Shell layer.
crabbyfiles-<version>-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /COMPONENTS="core,apps,apps\terminal,tools,tools\task_manager"
"%LocalAppData%\Programs\CrabbyFiles\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

Per-user by default (no admin); `/CURRENTUSER` / `/ALLUSERS`
force the scope (`PrivilegesRequiredOverridesAllowed=dialog
commandline`), `/DIR="C:\path"` overrides the install dir, and
optional tasks are `/TASKS="desktopicon,folderassoc,fileassoc"` (all
unchecked by default, including in silent installs; the shell
component likewise never installs unless named in `/COMPONENTS`).
Component names are the catalog ids from `packaging/suite-apps.tsv`
under `apps\` / `tools\`; the shell layer is the single `shell`
component (shell + its 8 surfaces, no per-surface components). The
post-install launch is `skipifsilent`, so silent installs never
open the app. These are the switches winget/Scoop/Chocolatey
manifests should use; the winget manifest plan and its blockers
(no published `setup.exe` release asset or hash yet; signing
preferred but not a winget requirement) are in `winget/README.md`.
