<#
.SYNOPSIS
  Build CrabbyFiles for Windows and zip the portable distribution.

.DESCRIPTION
  Builds crabbyfiles.exe AND crabby_shell.dll (the Explorer
  thumbnail-provider COM server; it must sit beside the exe or
  the Settings thumbnail toggle stays disabled), stages them
  with the README and user guide, and writes
  dist\crabbyfiles-<version>-windows-x64.zip.

  Run from anywhere; paths resolve from this script's location.
  Native Windows build (MSVC or GNU toolchain). For a cross
  build from Linux use package-zip.sh instead.

.PARAMETER Version
  Version string for the zip name. Defaults to the version in
  crates\app\Cargo.toml.

.PARAMETER SkipBuild
  Package the existing target\release binaries without building.

.PARAMETER AllowStubBinaries
  Dry-run/tests ONLY: permit packaging stub binaries. Without
  it (or CRABBY_ALLOW_STUB_BINARIES=1, the env twin the release
  dry-run sets for every packager), a .crabby-stub-binaries
  marker in target\release, or an exe/DLL that is not a PE32+
  x86-64 image, refuses -- same gate as package-zip.sh.
#>
[CmdletBinding()]
param(
    [string]$Version,
    [switch]$SkipBuild,
    [switch]$AllowStubBinaries
)

$ErrorActionPreference = 'Stop'

if ($env:CRABBY_ALLOW_STUB_BINARIES -and
    $env:CRABBY_ALLOW_STUB_BINARIES -notin @('0', '1')) {
    throw 'CRABBY_ALLOW_STUB_BINARIES must be unset, 0, or 1'
}
$AllowStub = $AllowStubBinaries -or
    ($env:CRABBY_ALLOW_STUB_BINARIES -eq '1')

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$ReleaseDir = Join-Path $RepoRoot 'target\release'
$DistDir = Join-Path $RepoRoot 'dist'

if (-not $Version) {
    $cargoToml = Get-Content (Join-Path $RepoRoot 'crates\app\Cargo.toml') -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw 'Could not parse version from crates\app\Cargo.toml; pass -Version'
    }
}

# The version names the stage dir that is Remove-Item -Recurse'd
# below, so it must be a plain version, never a path (same rule
# as package-zip.sh).
if ($Version.Length -gt 64 -or
    $Version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+([-.+][0-9A-Za-z.-]+)?$') {
    throw "Invalid version '$Version' (want e.g. 0.2.0 or 0.2.0-rc1)"
}

# The stage dir under dist\ is Remove-Item -Recurse'd below and
# the zip written beside it, so neither dist\ nor the stage dir
# may be a junction/symlink redirecting that recursive delete
# (and the zip) into its target -- same guard package-zip.sh
# has. Checked before anything is built or removed.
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
$StageName = "crabbyfiles-$Version-windows-x64"
$StageDir = Join-Path $DistDir $StageName
Assert-PlainDirectory $DistDir 'dist directory'
Assert-PlainDirectory $StageDir 'stage directory'

# A .crabby-stub-binaries marker (build-installer.ps1 stub mode)
# means target\release holds where.exe copies: zipping those as
# a release would ship stubs under a publishable name. Refuse
# unless stub packaging was explicitly opted into (dry-run /
# tests). Checked before anything is built or removed.
$StubMarker = Join-Path $ReleaseDir '.crabby-stub-binaries'
if (-not $AllowStub -and (Test-Path -LiteralPath $StubMarker)) {
    throw "$StubMarker exists (stub binaries, not a release; rebuild real binaries and delete the marker, or pass -AllowStubBinaries for a dry-run)"
}
if ($AllowStub) {
    Write-Warning 'Stub packaging allowed: stub/format checks skipped; this zip is NOT a release'
}

if (-not $SkipBuild) {
    Push-Location $RepoRoot
    try {
        # Both packages: the exe alone is an incomplete
        # distribution (no Explorer thumbnails).
        cargo build --release -p crabbyfiles -p crabby-shell-dll
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

$Exe = Join-Path $ReleaseDir 'crabbyfiles.exe'
$Dll = Join-Path $ReleaseDir 'crabby_shell.dll'
foreach ($file in @($Exe, $Dll)) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
        throw "Missing $file - build first (cargo build --release -p crabbyfiles -p crabby-shell-dll)"
    }
}

# PE32+ x86-64 gate (package-zip.sh twin): MZ magic, PE
# signature at e_lfanew, COFF machine 0x8664. Bounded header
# reads only, never a whole-file read.
function Assert-PeX64([string]$Path) {
    $stream = [System.IO.File]::OpenRead($Path)
    try {
        $head = New-Object byte[] 64
        if ($stream.Read($head, 0, 64) -lt 64 -or
            $head[0] -ne 0x4D -or $head[1] -ne 0x5A) {
            throw "Refusing to package: $Path is not a PE32+ x86-64 image (stub or wrong-arch binary?)"
        }
        $eLfanew = [System.BitConverter]::ToUInt32($head, 60)
        if ($eLfanew -lt 64 -or $eLfanew -gt 1048576 -or
            ($eLfanew + 6) -gt $stream.Length) {
            throw "Refusing to package: $Path is not a PE32+ x86-64 image (stub or wrong-arch binary?)"
        }
        $stream.Position = $eLfanew
        $pe = New-Object byte[] 6
        if ($stream.Read($pe, 0, 6) -lt 6 -or
            $pe[0] -ne 0x50 -or $pe[1] -ne 0x45 -or
            $pe[2] -ne 0 -or $pe[3] -ne 0 -or
            [System.BitConverter]::ToUInt16($pe, 4) -ne 0x8664) {
            throw "Refusing to package: $Path is not a PE32+ x86-64 image (stub or wrong-arch binary?)"
        }
    } finally {
        $stream.Dispose()
    }
}
if (-not $AllowStub) {
    Assert-PeX64 $Exe
    Assert-PeX64 $Dll
}

# Stage cleanup on failure: once this run has removed/recreated
# the stage dir, any later failure must not leave it in dist\
# (verify-release.sh reads it as an unlisted asset). The
# finally below is armed only from our own Remove-Item on, so
# preflight refusals leave a pre-existing stage dir untouched.
$StageCreated = $false
try {
if (Test-Path $StageDir) { Remove-Item $StageDir -Recurse -Force }
$StageCreated = $true
New-Item -ItemType Directory -Force -Path (Join-Path $StageDir 'docs') | Out-Null

Copy-Item $Exe $StageDir
Copy-Item $Dll $StageDir
Copy-Item (Join-Path $RepoRoot 'LICENSE') $StageDir
Copy-Item (Join-Path $RepoRoot 'README.md') $StageDir
Copy-Item (Join-Path $RepoRoot 'docs\USER_GUIDE.md') (Join-Path $StageDir 'docs')
Copy-Item (Join-Path $RepoRoot 'docs\SHELL_INTEGRATION.md') (Join-Path $StageDir 'docs')

$ZipPath = Join-Path $DistDir "$StageName.zip"
if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }
Compress-Archive -Path $StageDir -DestinationPath $ZipPath
# Remove the stage dir like the linux/macos twins: dist\ is
# the release directory verify-release.sh checks, and a
# leftover stage dir reads as an unlisted asset there.
Remove-Item $StageDir -Recurse -Force
$StageCreated = $false
} finally {
    if ($StageCreated -and (Test-Path $StageDir)) {
        Remove-Item $StageDir -Recurse -Force
    }
}

Write-Host "Wrote $ZipPath"
Write-Host "Contents: crabbyfiles.exe, crabby_shell.dll (keep them side by side), LICENSE, README.md, docs\"
$Hash = (Get-FileHash $ZipPath -Algorithm SHA256).Hash.ToLower()
Write-Host "$Hash  $StageName.zip"
Write-Host "Add that line to the release SHA256SUMS.txt."
