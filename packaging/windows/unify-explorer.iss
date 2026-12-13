; Inno Setup script for Unify Explorer (Windows).
; Build:  ISCC.exe packaging\windows\unify-explorer.iss
; Expects the release binary at target\release\unify-explorer.exe
; (cargo build --release on Windows, or the windows-gnu cross target).
; See installer-notes.md before shipping.

#define AppName "Unify Explorer"
#define AppVersion "0.1.0"
#define AppPublisher "Roshan Kumar Singh"
#define AppExeName "unify-explorer.exe"
#define RepoRoot "..\.."

[Setup]
AppId={{8F3A2C41-6D5E-4B7A-9C1D-2E4F6A8B0C12}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
LicenseFile=
OutputDir={#RepoRoot}\dist
OutputBaseFilename=unify-explorer-{#AppVersion}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Per-user install by default; no admin rights needed.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
UninstallDisplayIcon={app}\{#AppExeName}
; TODO(release): set SetupIconFile once a .ico is generated from assets\icon.svg.

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "folderassoc"; Description: "Open folders with Unify Explorer (directory context menu)"; GroupDescription: "Shell integration:"; Flags: unchecked

[Files]
Source: "{#RepoRoot}\target\release\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\docs\USER_GUIDE.md"; DestDir: "{app}\docs"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{group}\User Guide"; Filename: "{app}\docs\USER_GUIDE.md"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Registry]
; Optional, per-user only: "Open with Unify Explorer" on folders.
Root: HKCU; Subkey: "Software\Classes\Directory\shell\UnifyExplorer"; \
  ValueType: string; ValueName: ""; ValueData: "Open with Unify Explorer"; \
  Flags: uninsdeletekey; Tasks: folderassoc
Root: HKCU; Subkey: "Software\Classes\Directory\shell\UnifyExplorer\command"; \
  ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" ""%1"""; \
  Flags: uninsdeletekey; Tasks: folderassoc

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; \
  Flags: nowait postinstall skipifsilent
