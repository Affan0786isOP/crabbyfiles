<#
.SYNOPSIS
  Compile packaging/windows/crabbyfiles.iss with Inno Setup (ISCC),
  optionally with stub binaries and a silent install/uninstall smoke.

.DESCRIPTION
  Real build (release): build the suite first (exact -p list is in
  the .iss header), then:
      pwsh packaging/windows/build-installer.ps1
  Output: dist/crabbyfiles-<version>-setup.exe + its SHA-256.

  CI stub build (-StubBinaries -SmokeTest): copies a small signed
  Windows system binary (where.exe) as every catalog exe + the
  shell DLL, compiles the installer, then silently installs
  Compact, uninstalls, fresh-installs the default (Full) type,
  reinstalls with named components (proving the
  deselect-on-upgrade sweep), and silently uninstalls, asserting
  files at each step. This proves the .iss compiles and the
  component/silent switches work; it does NOT prove the real
  suite binaries work -- that is the full-build dispatch job and
  real-hardware smoke in installer-notes.md. Stub mode refuses to
  overwrite a target/release that already holds real binaries
  (no stub marker file) unless -Force is given.
#>
[CmdletBinding()]
param(
    [switch]$StubBinaries,
    [switch]$SmokeTest,
    [switch]$Force,
    [string]$IsccPath = ""
)
$ErrorActionPreference = "Stop"
# -Force only gates the stub overwrite below; alone it would be
# silently ignored while a real build runs.
if ($Force -and -not $StubBinaries) {
    throw "-Force only applies with -StubBinaries (it permits overwriting real binaries with stubs)."
}
$Root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$Iss = Join-Path $Root "packaging\windows\crabbyfiles.iss"
$ReleaseDir = Join-Path $Root "target\release"
$Marker = Join-Path $ReleaseDir ".crabby-stub-binaries"

# A junction/symlink output or stage directory would redirect the
# recursive deletes and writes below into its target, so existing
# destinations must be plain directories (same guard as
# package-zip.ps1). Checked before anything is deleted or written.
function Assert-PlainDirectory([string]$Path, [string]$What) {
    $item = Get-Item -LiteralPath $Path -Force `
        -ErrorAction SilentlyContinue
    if ($null -eq $item) { return }
    if ($item.Attributes -band
        [System.IO.FileAttributes]::ReparsePoint) {
        throw "$What is a junction/symlink: $Path (refusing)"
    }
    if (-not $item.PSIsContainer) {
        throw "$What is not a directory: $Path (refusing)"
    }
}

function Find-Iscc {
    if ($IsccPath) {
        if (-not (Test-Path $IsccPath -PathType Leaf)) {
            throw "-IsccPath '$IsccPath' is not an existing file."
        }
        return $IsccPath
    }
    $cmd = Get-Command "ISCC.exe" -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $candidates = @(
        (Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"),
        (Join-Path $env:ProgramFiles "Inno Setup 6\ISCC.exe"),
        "C:\ProgramData\chocolatey\lib\innosetup\tools\ISCC.exe"
    )
    foreach ($c in $candidates) {
        if ($c -and (Test-Path $c)) { return $c }
    }
    throw "ISCC.exe not found. Install Inno Setup 6 (choco install innosetup -y) or pass -IsccPath."
}

# Catalog binary names (column 2 of packaging/suite-apps.tsv).
$Catalog = Join-Path $Root "packaging\suite-apps.tsv"
$Binaries = Get-Content $Catalog |
    Where-Object { $_ -and -not $_.StartsWith("#") -and -not $_.StartsWith("id`t") } |
    ForEach-Object { ($_ -split "`t")[1] }
if ($Binaries.Count -eq 0) { throw "no binaries parsed from $Catalog" }

# Resolve ISCC before the stub copy overwrites target/release:
# a bad -IsccPath must fail before real binaries are replaced.
$Iscc = Find-Iscc

if ($StubBinaries) {
    Assert-PlainDirectory $ReleaseDir "target release directory"
    $existing = Join-Path $ReleaseDir "crabbyfiles.exe"
    if ((Test-Path $existing) -and -not (Test-Path $Marker) -and -not $Force) {
        throw "$existing exists without a stub marker; refusing to overwrite real binaries (pass -Force to replace)."
    }
    New-Item -ItemType Directory -Force $ReleaseDir | Out-Null
    $stubSource = Join-Path $env:SystemRoot "System32\where.exe"
    if (-not (Test-Path $stubSource)) { throw "stub source $stubSource not found" }
    foreach ($bin in $Binaries) {
        Copy-Item $stubSource (Join-Path $ReleaseDir "$bin.exe") -Force
    }
    Copy-Item $stubSource (Join-Path $ReleaseDir "crabby_shell.dll") -Force
    Set-Content $Marker "stub binaries for ISCC compile smoke; not a release" -Encoding ascii
    Write-Host "stub binaries: $($Binaries.Count) exes + crabby_shell.dll from where.exe"
}

# A stub marker with no -StubBinaries means target/release holds
# where.exe copies: compiling that as a "real" installer would
# produce a publishable-looking setup.exe full of stubs. Refuse.
if (-not $StubBinaries -and (Test-Path $Marker)) {
    throw "$Marker exists: target\release holds stub binaries. Rebuild the real suite (and delete the marker) before compiling a release installer."
}

# Preflight: ISCC compiles every [Files] entry, so a missing
# optional exe fails the build with a cryptic error. Name them all.
$missing = @()
foreach ($bin in $Binaries) {
    if (-not (Test-Path (Join-Path $ReleaseDir "$bin.exe"))) { $missing += "$bin.exe" }
}
if (-not (Test-Path (Join-Path $ReleaseDir "crabby_shell.dll"))) {
    $missing += "crabby_shell.dll"
}
if ($missing.Count -gt 0) {
    throw ("missing in target\release: " + ($missing -join ", ") +
        ". Build the suite first (cargo build --release, -p list in the .iss header) or pass -StubBinaries.")
}

Assert-PlainDirectory (Join-Path $Root "dist") "dist directory"
Write-Host "ISCC: $Iscc"
# The .iss itself refuses to compile over a stub marker (direct
# ISCC route); only this script's explicit -StubBinaries mode
# may pass the AllowStubBinaries preprocessor define.
$IsccArgs = @()
if ($StubBinaries) { $IsccArgs += "/DAllowStubBinaries" }
& $Iscc @IsccArgs $Iss
if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }

# Exact versioned output name from the .iss AppVersion: never pick
# up a stale setup.exe from an older version left in dist\.
$IssText = Get-Content $Iss -Raw
if ($IssText -notmatch '#define AppVersion "([^"]+)"') {
    throw "could not parse AppVersion from $Iss"
}
# AppVersion names a file under dist\; a path-shaped value must
# never traverse out of it (same plain-version rule as
# package-zip.ps1).
$AppVersion = $Matches[1]
if ($AppVersion.Length -gt 64 -or
    $AppVersion -notmatch '^[0-9]+\.[0-9]+\.[0-9]+([-.+][0-9A-Za-z.-]+)?$') {
    throw "invalid AppVersion '$AppVersion' in $Iss (want e.g. 0.2.0 or 0.2.0-rc1)"
}
$SetupName = "crabbyfiles-$AppVersion-setup.exe"
$SetupPath = Join-Path $Root "dist\$SetupName"
if (-not (Test-Path $SetupPath)) {
    throw "ISCC succeeded but $SetupPath was not produced"
}
$Setup = Get-Item $SetupPath
$Hash = (Get-FileHash $Setup.FullName -Algorithm SHA256).Hash.ToLower()
Write-Host "installer: $($Setup.FullName) ($($Setup.Length) bytes)"
Write-Host "sha256: $Hash  $($Setup.Name)"
Write-Host "SHA256SUMS.txt line: $Hash  $($Setup.Name)"

if ($SmokeTest) {
    $base = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:TEMP }
    if (-not $base) {
        throw "-SmokeTest needs RUNNER_TEMP or TEMP set for its install dir."
    }
    $Dir = Join-Path $base "crabby-install-smoke"
    Assert-PlainDirectory $Dir "installer smoke directory"
    if (Test-Path $Dir) { Remove-Item $Dir -Recurse -Force }

    function Invoke-Silent([string]$Exe, [string[]]$Arguments, [string]$What) {
        $proc = Start-Process $Exe -ArgumentList $Arguments -Wait -PassThru -NoNewWindow
        if ($proc.ExitCode -ne 0) {
            throw "$What failed with exit code $($proc.ExitCode)"
        }
        Write-Host "ok: $What"
    }
    function Assert-File([string]$Name, [bool]$ShouldExist, [string]$What) {
        $exists = Test-Path (Join-Path $Dir $Name)
        if ($exists -ne $ShouldExist) {
            throw "smoke: $Name existence=$exists, expected $ShouldExist ($What)"
        }
        Write-Host "ok: $Name present=$exists ($What)"
    }

    # 1. Compact silent install: core + DLL only.
    Invoke-Silent $Setup.FullName @(
        "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER",
        "/TYPE=compact", "/DIR=$Dir") "silent compact install"
    Assert-File "crabbyfiles.exe" $true "compact"
    Assert-File "crabby_shell.dll" $true "compact"
    Assert-File "crabby-terminal.exe" $false "compact excludes suite apps"
    Assert-File "unins000.exe" $true "uninstaller written"

    # Uninstall compact first: Inno remembers the previous
    # setup type per AppId, so a no-/TYPE reinstall over it
    # would (correctly) keep Compact instead of applying the
    # Full default, which only governs a first install.
    Invoke-Silent (Join-Path $Dir "unins000.exe") @(
        "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART") "silent uninstall (compact)"
    Assert-File "crabbyfiles.exe" $false "after uninstall (compact)"

    # 2. Default (no /TYPE) silent install = Full, the winget
    #    default: suite apps + tools land, shell layer does not.
    Invoke-Silent $Setup.FullName @(
        "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER",
        "/DIR=$Dir") "silent default (full) install"
    Assert-File "crabby-terminal.exe" $true "full includes suite apps"
    Assert-File "crabby-browser.exe" $true "full includes suite apps"
    Assert-File "crabby-agent.exe" $true "full includes agent CLI tool"
    Assert-File "crabby-agent-mcp.exe" $true "full includes agent MCP tool"
    Assert-File "crabby-agent-host.exe" $true "full includes agent host tool"
    Assert-File "crabby-compat.exe" $true "full includes compat tool"
    Assert-File "crabby-installer.exe" $true "full includes installer tool"
    Assert-File "crabby-shell.exe" $false "full excludes opt-in shell layer"

    # 3. Reinstall naming components: terminal + shell layer land,
    #    an unnamed app (browser) does not.
    Invoke-Silent $Setup.FullName @(
        "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER",
        "/COMPONENTS=core,apps,apps\terminal,shell", "/DIR=$Dir") `
        "silent component install"
    Assert-File "crabby-terminal.exe" $true "named component"
    Assert-File "crabby-shell.exe" $true "opt-in shell component"
    Assert-File "crabby-browser.exe" $false "unnamed component excluded"

    # 4. Back to compact: deselect-on-upgrade sweep removes them.
    Invoke-Silent $Setup.FullName @(
        "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER",
        "/TYPE=compact", "/DIR=$Dir") "silent compact reinstall (sweep)"
    Assert-File "crabby-terminal.exe" $false "deselect sweep"
    Assert-File "crabby-shell.exe" $false "deselect sweep (shell)"
    Assert-File "crabby-agent-host.exe" $false "deselect sweep (tools)"
    Assert-File "crabby-browser.exe" $false "deselect sweep (apps)"
    Assert-File "crabbyfiles.exe" $true "core survives sweep"

    # 5. Silent uninstall removes core + DLL.
    Invoke-Silent (Join-Path $Dir "unins000.exe") @(
        "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART") "silent uninstall"
    Assert-File "crabbyfiles.exe" $false "after uninstall"
    Assert-File "crabby_shell.dll" $false "after uninstall"
    Write-Host "installer smoke: all checks passed"
}
