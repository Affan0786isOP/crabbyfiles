; Inno Setup script for CrabbyFiles (Windows).
; Build:  ISCC.exe packaging\windows\crabbyfiles.iss
; Expects the release binaries at target\release\crabbyfiles.exe
; AND target\release\crabby_shell.dll (the Explorer thumbnail
; COM server; it must install beside the exe):
;   cargo build --release -p crabbyfiles -p crabby-shell-dll
; (native on Windows, or the windows-gnu cross target with the
; outputs copied to target\release\). For a portable zip
; instead, see package-zip.ps1 / package-zip.sh.
; See installer-notes.md before shipping.

#define AppName "CrabbyFiles"
#define AppVersion "0.1.3"
#define AppPublisher "Roshan Kumar Singh"
#define AppExeName "crabbyfiles.exe"
#define ShellDllName "crabby_shell.dll"
#define RepoRoot "..\.."

[Setup]
AppId={{8F3A2C41-6D5E-4B7A-9C1D-2E4F6A8B0C12}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL=https://crabbyfiles.com
AppSupportURL=https://github.com/crabbyfiles/crabbyfiles/issues
AppUpdatesURL=https://github.com/crabbyfiles/crabbyfiles/releases
VersionInfoVersion={#AppVersion}.0
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}.0
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
LicenseFile={#RepoRoot}\LICENSE
OutputDir={#RepoRoot}\dist
OutputBaseFilename=crabbyfiles-{#AppVersion}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Per-user install by default; no admin rights needed.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName} {#AppVersion}
CloseApplications=yes
RestartApplications=no
SetupIconFile={#RepoRoot}\assets\icons\crabbyfiles.ico
; NOTE: installer is unsigned until Authenticode signing exists;
; SmartScreen will warn. Never imply otherwise in release notes.

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "folderassoc"; Description: "Open folders with CrabbyFiles (directory context menu)"; GroupDescription: "Shell integration:"; Flags: unchecked

[Files]
Source: "{#RepoRoot}\target\release\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion
; Explorer thumbnail provider (in-proc COM server). Must land
; beside the exe; registration itself is opt-in in the app
; (Settings -> System) or via regsvr32, never silent here.
; restartreplace: Explorer may have the DLL loaded on upgrade.
Source: "{#RepoRoot}\target\release\{#ShellDllName}"; DestDir: "{app}"; Flags: ignoreversion restartreplace
Source: "{#RepoRoot}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\docs\USER_GUIDE.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "{#RepoRoot}\docs\SHELL_INTEGRATION.md"; DestDir: "{app}\docs"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{group}\User Guide"; Filename: "{app}\docs\USER_GUIDE.md"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Registry]
; Optional, per-user only: "Open with CrabbyFiles" on folders.
Root: HKCU; Subkey: "Software\Classes\Directory\shell\CrabbyFiles"; \
  ValueType: string; ValueName: ""; ValueData: "Open with CrabbyFiles"; \
  Flags: uninsdeletekey; Tasks: folderassoc
Root: HKCU; Subkey: "Software\Classes\Directory\shell\CrabbyFiles\command"; \
  ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" ""%1"""; \
  Flags: uninsdeletekey; Tasks: folderassoc

[UninstallRun]
; Remove shell registration the app may have written opt-in
; (default folder handler, context menus, thumbnail COM CLSID)
; so uninstall does not leave registry entries pointing at a
; deleted exe/DLL. Headless CLI; per-user (HKCU) like the
; registration itself. skipifdoesntexist: never block uninstall.
Filename: "{app}\{#AppExeName}"; Parameters: "--unregister-shell"; \
  Flags: runhidden skipifdoesntexist; RunOnceId: "UnregisterShell"

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; \
  Flags: nowait postinstall skipifsilent
