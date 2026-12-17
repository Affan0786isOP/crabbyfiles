# Windows installer

CrabbyFiles ships a proper Inno Setup installer
(`packaging/windows/crabbyfiles.iss`), built and silent-tested in CI
on every push (artifact: `crabbyfiles-windows-installer`).

![Installer preview](installer-preview.png)

*Preview rendering of the wizard layout; the real wizard is the
standard Inno Setup modern style with the CrabbyFiles icon.*

## What it does

- Per-user install by default (`%LocalAppData%\Programs\CrabbyFiles`,
  no admin prompt); all-users / Program Files via the install-mode
  dialog or `/ALLUSERS`.
- Start Menu folder (app, User Guide, Uninstall); desktop icon opt-in.
- Context menus (opt-in task, on by default): "Open with CrabbyFiles"
  on folders, folder background, and drives, with app icon. It never
  replaces Explorer as the Windows shell; default-handler registration
  stays opt-in in Settings -> System.
- Installs `crabbyfiles.exe` + `crabby_shell.dll` side by side.
- Uninstall cleans up: runs `crabbyfiles --unregister-shell` and
  `regsvr32 /u crabby_shell.dll` first, then removes files, shortcuts,
  context-menu keys, and the uninstall registry entry. User settings
  in `%AppData%` are kept.

## Silent install / uninstall (winget-ready)

```powershell
crabbyfiles-0.1.3-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
crabbyfiles-0.1.3-setup.exe /VERYSILENT /DIR="C:\Tools\CrabbyFiles" /TASKS="desktopicon,folderassoc"
& "$env:LOCALAPPDATA\Programs\CrabbyFiles\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

Draft winget manifests live in `packaging/windows/winget/`; submit to
microsoft/winget-pkgs only after a release publishes the setup asset
with its real SHA256.

## Signing status

Builds are unsigned (pre-release): SmartScreen warns on first run.
Verify the SHA256 against the release `SHA256SUMS.txt` before
"More info -> Run anyway". Code signing remains the fix.
