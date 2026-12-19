; Inno Setup script for CrabbyFiles + the Crabby suite (Windows).
; Build:  ISCC.exe packaging\windows\crabbyfiles.iss
; Expects EVERY suite binary at target\release\<binary>.exe plus
; target\release\crabby_shell.dll (the Explorer thumbnail COM
; server; it must install beside crabbyfiles.exe):
;   cargo build --release -p crabbyfiles -p crabby-shell-dll -p crabby-archive -p crabby-browser -p crabby-calculator -p crabby-calendar -p crabby-clipboard -p crabby-clock -p crabby-image-viewer -p crabby-mail -p crabby-media -p crabby-notes -p crabby-office -p crabby-paint -p crabby-pdf -p crabby-terminal -p crabby-text-editor -p crabby-backup -p crabby-devmgr -p crabby-diskmgr -p crabby-eventviewer -p crabby-firewall -p crabby-recovery -p crabby-security -p crabby-services -p crabby-store -p crabby-task-manager -p crabby-installer -p crabby-agent -p crabby-agent-host -p crabby-compat -p crabby-shell -p crabby-launcher -p crabby-notifications -p crabby-quicksettings -p crabby-search -p crabby-widgets -p crabby-wm -p crabby-lock -p crabby-login
; (native on Windows, or the windows-gnu cross target with the
; outputs copied to target\release\). ISCC compiles every
; [Files] entry into the installer even if its component is
; deselected at install time, so a missing optional exe fails
; the installer build, and "CrabbyFiles only" saves disk space,
; not download size. For a portable zip instead, see
; package-zip.ps1 / package-zip.sh (core only).
; (-p crabby-agent builds both crabby-agent.exe and the
; headless crabby-agent-mcp.exe; the agent tools are
; tools components with no Start Menu shortcuts.)
; App catalog: packaging/suite-apps.tsv (checked against this
; file by packaging/check-suite-catalog.py). See
; installer-notes.md before shipping.
;
; Silent / scripted installs (winget-ready, see winget/README.md):
;   setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
;       full suite apps + tools (shell layer NOT included)
;   setup.exe /VERYSILENT ... /TYPE=compact
;       CrabbyFiles core only
;   setup.exe /VERYSILENT ... /COMPONENTS="core,apps,apps\terminal,tools,tools\task_manager"
;       exactly those components (include parent groups; core is
;       fixed and installs regardless). Add "shell" for the
;       opt-in Crabby Shell layer (crabby-shell plus its launcher/
;       notifications/quicksettings/search/widgets/wm/lock/login
;       surfaces, which get no Start Menu shortcuts).
;   /TASKS="desktopicon,folderassoc"  optional tasks (off by default)
;   /CURRENTUSER | /ALLUSERS, /DIR="C:\path"  scope / location
; Uninstall: unins000.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART

#define AppName "CrabbyFiles"
#define AppVersion "0.2.0"
#define AppPublisher "Roshan Kumar Singh"
#define AppExeName "crabbyfiles.exe"
#define ShellDllName "crabby_shell.dll"
#define RepoRoot "..\.."

; Stub-marker guard: build-installer.ps1 -StubBinaries copies
; where.exe over every catalog exe and leaves this marker. A
; direct ISCC compile over those stubs would produce a
; publishable-looking setup.exe full of stubs, so refuse at
; preprocessor time. Only build-installer.ps1's explicit
; -StubBinaries mode passes /DAllowStubBinaries.
#ifexist RepoRoot + "\target\release\.crabby-stub-binaries"
#ifndef AllowStubBinaries
#error Stub binaries marker present (target\release\.crabby-stub-binaries): rebuild the real suite and delete the marker, or compile via build-installer.ps1 -StubBinaries for a stub smoke build.
#endif
#endif

[Setup]
; AppId is the upgrade/uninstall identity: do not change it for
; the suite, or existing installs stop upgrading in place.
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
; Suite shortcuts live in the existing CrabbyFiles Start Menu
; group so upgrades keep cleaning up the same folder.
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
; Windows 10 1809 (build 17763) floor: the oldest Windows the
; suite is expected to run on; older builds get Inno's
; version refusal instead of a broken install.
MinVersion=10.0.17763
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

[Messages]
; Unsigned-build honesty in the wizard itself (no extra
; InfoBeforeFile to keep in sync): SmartScreen will already
; have warned; say plainly why and what to verify.
WelcomeLabel2=This will install [name/ver] on your computer.%n%nThis build is unsigned: Windows SmartScreen may warn that the publisher is unknown. That is expected until code signing exists, but only continue if you downloaded this installer from the official CrabbyFiles GitHub release and its SHA-256 matches that release's SHA256SUMS.txt.%n%nIt is recommended that you close all other applications before continuing.

[Types]
Name: "full"; Description: "CrabbyFiles + suite apps and tools"
Name: "compact"; Description: "CrabbyFiles only"
Name: "custom"; Description: "Custom selection"; Flags: iscustom

[Components]
Name: "core"; Description: "CrabbyFiles (core file explorer, always installed)"; Types: full compact custom; Flags: fixed
Name: "apps"; Description: "Suite apps"; Types: full
Name: "apps\archive"; Description: "Crabby Archive: Archive manager (ZIP, TAR, gzip, xz, bzip2, zstd, 7z, RAR5)"; Types: full
Name: "apps\browser"; Description: "Crabby Browser: Tabbed browser shell on the Crabby UI engine"; Types: full
Name: "apps\calculator"; Description: "Crabby Calculator: Standard, scientific and programmer calculator with unit conversion"; Types: full
Name: "apps\calendar"; Description: "Crabby Calendar: Calendar with recurrence, reminders and ICS import/export"; Types: full
Name: "apps\clipboard"; Description: "Crabby Clipboard: Clipboard history with search, pins and sensitive-entry masking"; Types: full
Name: "apps\clock"; Description: "Crabby Clock: World clock, stopwatch, timers and alarms"; Types: full
Name: "apps\image_viewer"; Description: "Crabby Image Viewer: Photo viewer with zoom, gallery and EXIF"; Types: full
Name: "apps\mail"; Description: "Crabby Mail: Local-first mail client (sync is still stubbed)"; Types: full
Name: "apps\media"; Description: "Crabby Media: Music and video player and library"; Types: full
Name: "apps\notes"; Description: "Crabby Notes: Notebooks, tags and markdown notes"; Types: full
Name: "apps\office"; Description: "Crabby Office: Writer, Sheets and Slides office suite (early, demo data)"; Types: full
Name: "apps\paint"; Description: "Crabby Paint: Lightweight raster drawing"; Types: full
Name: "apps\pdf"; Description: "Crabby PDF: PDF reader and editor-lite"; Types: full
Name: "apps\terminal"; Description: "Crabby Terminal: Tabbed terminal"; Types: full
Name: "apps\text_editor"; Description: "Crabby Text Editor: Tabbed text editor with syntax highlighting and find/replace"; Types: full
Name: "tools"; Description: "System tools"; Types: full
Name: "tools\backup"; Description: "Crabby Backup: Local snapshot backup with verify and restore"; Types: full
Name: "tools\devmgr"; Description: "Crabby Device Manager: Hardware and device manager"; Types: full
Name: "tools\diskmgr"; Description: "Crabby Disk Management: Disks, partitions and volumes tool"; Types: full
Name: "tools\eventviewer"; Description: "Crabby Event Viewer: System log viewer"; Types: full
Name: "tools\firewall"; Description: "Crabby Firewall: Firewall status and rules manager"; Types: full
Name: "tools\recovery"; Description: "Crabby Recovery: Restore points, backup status and gated recovery options"; Types: full
Name: "tools\security"; Description: "Crabby Security Center: Protection-status overview and privacy toggles (not an antivirus)"; Types: full
Name: "tools\services"; Description: "Crabby Services: Service manager"; Types: full
Name: "tools\store"; Description: "Crabby Store: Crabby suite app catalog and updater"; Types: full
Name: "tools\task_manager"; Description: "Crabby Task Manager: CPU, memory and process manager"; Types: full
Name: "tools\installer"; Description: "Crabby Installer: Calamares-style distro installer prototype and first-boot wizard (dry-run only)"; Types: full
Name: "tools\agent"; Description: "Crabby Agent: Semantic action bus CLI for the Crabby suite (permission-gated, not a GUI app)"; Types: full
Name: "tools\agent_mcp"; Description: "Crabby Agent MCP: MCP stdio adapter for the Crabby action bus (for agent tools, not interactive)"; Types: full
Name: "tools\agent_host"; Description: "Crabby Agent Host: GUI approval window and MCP host for the Crabby semantic action bus (live app state, deny by default)"; Types: full
Name: "tools\compat"; Description: "Crabby Compat: Proton/Wine detection and dry-run launch/VM plans (plan-only CLI, executes nothing)"; Types: full
; The shell layer is opt-in only: in no Type (so unchecked by
; default; "unchecked" is a [Tasks] flag, not a [Components]
; flag), never a shell replacement, and installing it does
; not register autostart or change the Windows shell.
Name: "shell"; Description: "Crabby Shell layer: taskbar/control center plus launcher, notifications, quick settings, search, widgets, window management, lock and login previews (opt-in, not a shell replacement)"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "folderassoc"; Description: "Open folders with CrabbyFiles (directory context menu)"; GroupDescription: "Shell integration:"; Flags: unchecked

[Files]
Source: "{#RepoRoot}\target\release\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion; Components: core
; Explorer thumbnail provider (in-proc COM server). Must land
; beside the exe; registration itself is opt-in in the app
; (Settings -> System) or via regsvr32, never silent here.
; restartreplace: Explorer may have the DLL loaded on upgrade.
Source: "{#RepoRoot}\target\release\{#ShellDllName}"; DestDir: "{app}"; Flags: ignoreversion restartreplace; Components: core
Source: "{#RepoRoot}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion; Components: core
Source: "{#RepoRoot}\README.md"; DestDir: "{app}"; Flags: ignoreversion; Components: core
Source: "{#RepoRoot}\docs\USER_GUIDE.md"; DestDir: "{app}\docs"; Flags: ignoreversion; Components: core
Source: "{#RepoRoot}\docs\SHELL_INTEGRATION.md"; DestDir: "{app}\docs"; Flags: ignoreversion; Components: core
Source: "{#RepoRoot}\target\release\crabby-archive.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\archive
Source: "{#RepoRoot}\target\release\crabby-browser.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\browser
Source: "{#RepoRoot}\target\release\crabby-calculator.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\calculator
Source: "{#RepoRoot}\target\release\crabby-calendar.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\calendar
Source: "{#RepoRoot}\target\release\crabby-clipboard.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\clipboard
Source: "{#RepoRoot}\target\release\crabby-clock.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\clock
Source: "{#RepoRoot}\target\release\crabby-image-viewer.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\image_viewer
Source: "{#RepoRoot}\target\release\crabby-mail.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\mail
Source: "{#RepoRoot}\target\release\crabby-media.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\media
Source: "{#RepoRoot}\target\release\crabby-notes.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\notes
Source: "{#RepoRoot}\target\release\crabby-office.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\office
Source: "{#RepoRoot}\target\release\crabby-paint.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\paint
Source: "{#RepoRoot}\target\release\crabby-pdf.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\pdf
Source: "{#RepoRoot}\target\release\crabby-terminal.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\terminal
Source: "{#RepoRoot}\target\release\crabby-text-editor.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: apps\text_editor
Source: "{#RepoRoot}\target\release\crabby-backup.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\backup
Source: "{#RepoRoot}\target\release\crabby-devmgr.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\devmgr
Source: "{#RepoRoot}\target\release\crabby-diskmgr.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\diskmgr
Source: "{#RepoRoot}\target\release\crabby-eventviewer.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\eventviewer
Source: "{#RepoRoot}\target\release\crabby-firewall.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\firewall
Source: "{#RepoRoot}\target\release\crabby-recovery.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\recovery
Source: "{#RepoRoot}\target\release\crabby-security.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\security
Source: "{#RepoRoot}\target\release\crabby-services.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\services
Source: "{#RepoRoot}\target\release\crabby-store.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\store
Source: "{#RepoRoot}\target\release\crabby-task-manager.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\task_manager
Source: "{#RepoRoot}\target\release\crabby-installer.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\installer
Source: "{#RepoRoot}\target\release\crabby-agent.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\agent
Source: "{#RepoRoot}\target\release\crabby-agent-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\agent_mcp
Source: "{#RepoRoot}\target\release\crabby-agent-host.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\agent_host
Source: "{#RepoRoot}\target\release\crabby-compat.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: tools\compat
Source: "{#RepoRoot}\target\release\crabby-shell.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: shell
; Shell surfaces: no [Icons] entries (nodisplay in the catalog);
; they are launched by the shell layer, not from the Start Menu.
Source: "{#RepoRoot}\target\release\crabby-launcher.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: shell
Source: "{#RepoRoot}\target\release\crabby-notifications.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: shell
Source: "{#RepoRoot}\target\release\crabby-quicksettings.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: shell
Source: "{#RepoRoot}\target\release\crabby-search.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: shell
Source: "{#RepoRoot}\target\release\crabby-widgets.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: shell
Source: "{#RepoRoot}\target\release\crabby-wm.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: shell
Source: "{#RepoRoot}\target\release\crabby-lock.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: shell
Source: "{#RepoRoot}\target\release\crabby-login.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: shell

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Components: core
Name: "{group}\User Guide"; Filename: "{app}\docs\USER_GUIDE.md"; Components: core
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon; Components: core
Name: "{group}\Crabby Archive"; Filename: "{app}\crabby-archive.exe"; WorkingDir: "{app}"; Comment: "Archive manager (ZIP, TAR, gzip, xz, bzip2, zstd, 7z, RAR5)"; Components: apps\archive
Name: "{group}\Crabby Browser"; Filename: "{app}\crabby-browser.exe"; WorkingDir: "{app}"; Comment: "Tabbed browser shell on the Crabby UI engine"; Components: apps\browser
Name: "{group}\Crabby Calculator"; Filename: "{app}\crabby-calculator.exe"; WorkingDir: "{app}"; Comment: "Standard, scientific and programmer calculator with unit conversion"; Components: apps\calculator
Name: "{group}\Crabby Calendar"; Filename: "{app}\crabby-calendar.exe"; WorkingDir: "{app}"; Comment: "Calendar with recurrence, reminders and ICS import/export"; Components: apps\calendar
Name: "{group}\Crabby Clipboard"; Filename: "{app}\crabby-clipboard.exe"; WorkingDir: "{app}"; Comment: "Clipboard history with search, pins and sensitive-entry masking"; Components: apps\clipboard
Name: "{group}\Crabby Clock"; Filename: "{app}\crabby-clock.exe"; WorkingDir: "{app}"; Comment: "World clock, stopwatch, timers and alarms"; Components: apps\clock
Name: "{group}\Crabby Image Viewer"; Filename: "{app}\crabby-image-viewer.exe"; WorkingDir: "{app}"; Comment: "Photo viewer with zoom, gallery and EXIF"; Components: apps\image_viewer
Name: "{group}\Crabby Mail"; Filename: "{app}\crabby-mail.exe"; WorkingDir: "{app}"; Comment: "Local-first mail client (sync is still stubbed)"; Components: apps\mail
Name: "{group}\Crabby Media"; Filename: "{app}\crabby-media.exe"; WorkingDir: "{app}"; Comment: "Music and video player and library"; Components: apps\media
Name: "{group}\Crabby Notes"; Filename: "{app}\crabby-notes.exe"; WorkingDir: "{app}"; Comment: "Notebooks, tags and markdown notes"; Components: apps\notes
Name: "{group}\Crabby Office"; Filename: "{app}\crabby-office.exe"; WorkingDir: "{app}"; Comment: "Writer, Sheets and Slides office suite (early, demo data)"; Components: apps\office
Name: "{group}\Crabby Paint"; Filename: "{app}\crabby-paint.exe"; WorkingDir: "{app}"; Comment: "Lightweight raster drawing"; Components: apps\paint
Name: "{group}\Crabby PDF"; Filename: "{app}\crabby-pdf.exe"; WorkingDir: "{app}"; Comment: "PDF reader and editor-lite"; Components: apps\pdf
Name: "{group}\Crabby Terminal"; Filename: "{app}\crabby-terminal.exe"; WorkingDir: "{app}"; Comment: "Tabbed terminal"; Components: apps\terminal
Name: "{group}\Crabby Text Editor"; Filename: "{app}\crabby-text-editor.exe"; WorkingDir: "{app}"; Comment: "Tabbed text editor with syntax highlighting and find/replace"; Components: apps\text_editor
Name: "{group}\Crabby Backup"; Filename: "{app}\crabby-backup.exe"; WorkingDir: "{app}"; Comment: "Local snapshot backup with verify and restore"; Components: tools\backup
Name: "{group}\Crabby Device Manager"; Filename: "{app}\crabby-devmgr.exe"; WorkingDir: "{app}"; Comment: "Hardware and device manager"; Components: tools\devmgr
Name: "{group}\Crabby Disk Management"; Filename: "{app}\crabby-diskmgr.exe"; WorkingDir: "{app}"; Comment: "Disks, partitions and volumes tool"; Components: tools\diskmgr
Name: "{group}\Crabby Event Viewer"; Filename: "{app}\crabby-eventviewer.exe"; WorkingDir: "{app}"; Comment: "System log viewer"; Components: tools\eventviewer
Name: "{group}\Crabby Firewall"; Filename: "{app}\crabby-firewall.exe"; WorkingDir: "{app}"; Comment: "Firewall status and rules manager"; Components: tools\firewall
Name: "{group}\Crabby Recovery"; Filename: "{app}\crabby-recovery.exe"; WorkingDir: "{app}"; Comment: "Restore points, backup status and gated recovery options"; Components: tools\recovery
Name: "{group}\Crabby Security Center"; Filename: "{app}\crabby-security.exe"; WorkingDir: "{app}"; Comment: "Protection-status overview and privacy toggles (not an antivirus)"; Components: tools\security
Name: "{group}\Crabby Services"; Filename: "{app}\crabby-services.exe"; WorkingDir: "{app}"; Comment: "Service manager"; Components: tools\services
Name: "{group}\Crabby Store"; Filename: "{app}\crabby-store.exe"; WorkingDir: "{app}"; Comment: "Crabby suite app catalog and updater"; Components: tools\store
Name: "{group}\Crabby Task Manager"; Filename: "{app}\crabby-task-manager.exe"; WorkingDir: "{app}"; Comment: "CPU, memory and process manager"; Components: tools\task_manager
Name: "{group}\Crabby Agent Host"; Filename: "{app}\crabby-agent-host.exe"; WorkingDir: "{app}"; Comment: "GUI approval window and MCP host for the Crabby semantic action bus (live app state, deny by default)"; Components: tools\agent_host
Name: "{group}\Crabby Shell"; Filename: "{app}\crabby-shell.exe"; WorkingDir: "{app}"; Comment: "Taskbar, launcher, task manager and control center (shell layer, not a shell replacement)"; Components: shell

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

[UninstallDelete]
; Inno already removes every file/shortcut/registry entry it
; installed (all selected components). These only sweep the
; now-empty directories. User settings under %AppData% and any
; files the user added to {app} are deliberately left alone.
Type: dirifempty; Name: "{app}\docs"
Type: dirifempty; Name: "{app}"

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; \
  Flags: nowait postinstall skipifsilent; Components: core

[Code]
// Inno does not delete files of a component that was installed
// by a previous version but deselected on upgrade. Sweep those
// suite exes and their Start Menu shortcuts after install so
// "Custom selection" can also shrink an existing install.
// Only our own known filenames inside {app} / {group} are touched.
procedure RemoveIfDeselected(const Component, ExeName, ShortcutName: String);
begin
  if not IsComponentSelected(Component) then
  begin
    DeleteFile(ExpandConstant('{app}\' + ExeName));
    DeleteFile(ExpandConstant('{group}\' + ShortcutName + '.lnk'));
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    RemoveIfDeselected('apps\archive', 'crabby-archive.exe', 'Crabby Archive');
    RemoveIfDeselected('apps\browser', 'crabby-browser.exe', 'Crabby Browser');
    RemoveIfDeselected('apps\calculator', 'crabby-calculator.exe', 'Crabby Calculator');
    RemoveIfDeselected('apps\calendar', 'crabby-calendar.exe', 'Crabby Calendar');
    RemoveIfDeselected('apps\clipboard', 'crabby-clipboard.exe', 'Crabby Clipboard');
    RemoveIfDeselected('apps\clock', 'crabby-clock.exe', 'Crabby Clock');
    RemoveIfDeselected('apps\image_viewer', 'crabby-image-viewer.exe', 'Crabby Image Viewer');
    RemoveIfDeselected('apps\mail', 'crabby-mail.exe', 'Crabby Mail');
    RemoveIfDeselected('apps\media', 'crabby-media.exe', 'Crabby Media');
    RemoveIfDeselected('apps\notes', 'crabby-notes.exe', 'Crabby Notes');
    RemoveIfDeselected('apps\office', 'crabby-office.exe', 'Crabby Office');
    RemoveIfDeselected('apps\paint', 'crabby-paint.exe', 'Crabby Paint');
    RemoveIfDeselected('apps\pdf', 'crabby-pdf.exe', 'Crabby PDF');
    RemoveIfDeselected('apps\terminal', 'crabby-terminal.exe', 'Crabby Terminal');
    RemoveIfDeselected('apps\text_editor', 'crabby-text-editor.exe', 'Crabby Text Editor');
    RemoveIfDeselected('tools\backup', 'crabby-backup.exe', 'Crabby Backup');
    RemoveIfDeselected('tools\devmgr', 'crabby-devmgr.exe', 'Crabby Device Manager');
    RemoveIfDeselected('tools\diskmgr', 'crabby-diskmgr.exe', 'Crabby Disk Management');
    RemoveIfDeselected('tools\eventviewer', 'crabby-eventviewer.exe', 'Crabby Event Viewer');
    RemoveIfDeselected('tools\firewall', 'crabby-firewall.exe', 'Crabby Firewall');
    RemoveIfDeselected('tools\recovery', 'crabby-recovery.exe', 'Crabby Recovery');
    RemoveIfDeselected('tools\security', 'crabby-security.exe', 'Crabby Security Center');
    RemoveIfDeselected('tools\services', 'crabby-services.exe', 'Crabby Services');
    RemoveIfDeselected('tools\store', 'crabby-store.exe', 'Crabby Store');
    RemoveIfDeselected('tools\task_manager', 'crabby-task-manager.exe', 'Crabby Task Manager');
    RemoveIfDeselected('tools\installer', 'crabby-installer.exe', 'Crabby Installer');
    RemoveIfDeselected('tools\agent', 'crabby-agent.exe', 'Crabby Agent');
    RemoveIfDeselected('tools\agent_mcp', 'crabby-agent-mcp.exe', 'Crabby Agent MCP');
    RemoveIfDeselected('tools\agent_host', 'crabby-agent-host.exe', 'Crabby Agent Host');
    RemoveIfDeselected('tools\compat', 'crabby-compat.exe', 'Crabby Compat');
    RemoveIfDeselected('shell', 'crabby-shell.exe', 'Crabby Shell');
    RemoveIfDeselected('shell', 'crabby-launcher.exe', 'Crabby Launcher');
    RemoveIfDeselected('shell', 'crabby-notifications.exe', 'Crabby Notifications');
    RemoveIfDeselected('shell', 'crabby-quicksettings.exe', 'Crabby Quick Settings');
    RemoveIfDeselected('shell', 'crabby-search.exe', 'Crabby Search');
    RemoveIfDeselected('shell', 'crabby-widgets.exe', 'Crabby Widgets');
    RemoveIfDeselected('shell', 'crabby-wm.exe', 'Crabby Window Management');
    RemoveIfDeselected('shell', 'crabby-lock.exe', 'Crabby Lock (Preview)');
    RemoveIfDeselected('shell', 'crabby-login.exe', 'Crabby Login (Preview)');
  end;
end;
