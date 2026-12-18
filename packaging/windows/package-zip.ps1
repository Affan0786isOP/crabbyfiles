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
#>
[CmdletBinding()]
param(
    [string]$Version,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'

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
    if (-not (Test-Path $file)) {
        throw "Missing $file - build first (cargo build --release -p crabbyfiles -p crabby-shell-dll)"
    }
}

$StageName = "crabbyfiles-$Version-windows-x64"
$StageDir = Join-Path $DistDir $StageName
if (Test-Path $StageDir) { Remove-Item $StageDir -Recurse -Force }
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

Write-Host "Wrote $ZipPath"
Write-Host "Contents: crabbyfiles.exe, crabby_shell.dll (keep them side by side), LICENSE, README.md, docs\"
$Hash = (Get-FileHash $ZipPath -Algorithm SHA256).Hash.ToLower()
Write-Host "$Hash  $StageName.zip"
Write-Host "Add that line to the release SHA256SUMS.txt."
