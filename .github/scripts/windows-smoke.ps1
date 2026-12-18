# CrabbyFiles Windows GUI smoke test for GitHub Actions (windows-latest).
# Hard asserts: GUI subsystem, window title, process alive, single instance.
# Synthetic double-click (WM_LBUTTONDBLCLK sequence) is hard-asserted via
# window-title change; tab "+" click is evidence-only (screenshot diff),
# because tab count is not observable from outside the process.
[CmdletBinding()]
param(
  [string]$Exe = "target/release/crabbyfiles.exe",
  [string]$OutDir = "smoke-out"
)
$ErrorActionPreference = "Stop"
# Validate before creating anything: empty/whitespace -Exe or -OutDir
# used to fail obscurely inside New-Item/Resolve-Path after side effects.
foreach ($pair in @(@("-Exe", $Exe), @("-OutDir", $OutDir))) {
  if ([string]::IsNullOrWhiteSpace($pair[1])) { throw "$($pair[0]) must not be empty" }
}
if (-not (Test-Path -LiteralPath $Exe -PathType Leaf)) { throw "-Exe not found: $Exe" }
# Destination guard, mirroring package-zip.ps1: the log is appended
# and screenshots written under -OutDir, and fixture/settings files
# under the crabby-smoke temp root, so none of those directories or
# files may be a junction/symlink redirecting the writes into its
# target. Checked before anything is created or launched.
function Assert-PlainDirectory([string]$Path, [string]$What) {
  $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
  if ($null -eq $item) { return }
  if ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
    throw "$What is a junction/symlink: $Path (refusing)"
  }
  if (-not $item.PSIsContainer) {
    throw "$What is not a directory: $Path (refusing)"
  }
}
function Assert-PlainFile([string]$Path, [string]$What) {
  $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
  if ($null -eq $item) { return }
  if ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
    throw "$What is a junction/symlink: $Path (refusing)"
  }
  if ($item.PSIsContainer) {
    throw "$What is not a file: $Path (refusing)"
  }
}
$log = Join-Path $OutDir "windows-smoke.log"
Assert-PlainDirectory $OutDir 'output directory'
Assert-PlainFile $log 'smoke log'
foreach ($shot in @("01-launch.png", "02-after-double-click.png",
                    "03-after-tab-plus.png", "04-single-instance.png")) {
  Assert-PlainFile (Join-Path $OutDir $shot) 'screenshot'
}
New-Item -ItemType Directory -Force $OutDir | Out-Null
function Log($m) { $line = "[{0}] {1}" -f (Get-Date -Format "HH:mm:ss"), $m; Write-Host $line; Add-Content $log $line }
$failures = @()
function Check($name, $ok, $detail) {
  if ($ok) { Log "PASS $name $detail" } else { Log "FAIL $name $detail"; $script:failures += $name }
}

# --- PE subsystem (2 = GUI, 3 = console) ---
# Bounded header read with signature/bounds checks: the old whole-file
# read threw on truncated files and could read a "subsystem" out of any
# random file that happened to have the right bytes at the offset.
$subsystem = $null
$fs = [IO.File]::OpenRead((Resolve-Path $Exe))
try {
  $head = New-Object byte[] 4096
  $read = $fs.Read($head, 0, $head.Length)
  if ($read -ge 0x40 -and $head[0] -eq 0x4D -and $head[1] -eq 0x5A) {
    $eLfanew = [BitConverter]::ToInt32($head, 0x3c)
    # PE signature (4) + COFF header (20) + optional header up to the
    # subsystem field at +68 must all lie inside what was read.
    if ($eLfanew -ge 0x40 -and ($eLfanew + 24 + 70) -le $read -and
        $head[$eLfanew] -eq 0x50 -and $head[$eLfanew + 1] -eq 0x45 -and
        $head[$eLfanew + 2] -eq 0 -and $head[$eLfanew + 3] -eq 0) {
      $subsystem = [BitConverter]::ToUInt16($head, $eLfanew + 24 + 68)
    }
  }
} finally { $fs.Dispose() }
Check "gui-subsystem" ($subsystem -eq 2) "subsystem=$subsystem (2=GUI, blank=not a PE)"

# --- Isolated profile + fixture folders (folders only: any row click is safe) ---
# Pick the temp base first: Join-Path $env:RUNNER_TEMP throws when the
# variable is unset, so the old fallback line below it never ran.
$tempBase = $env:RUNNER_TEMP
if ([string]::IsNullOrWhiteSpace($tempBase)) { $tempBase = $env:TEMP }
if ([string]::IsNullOrWhiteSpace($tempBase)) { throw "neither RUNNER_TEMP nor TEMP is set" }
$root = Join-Path $tempBase "crabby-smoke"
$fixture = Join-Path $root "Fixture"
$env:CRABBY_SETTINGS_FILE = Join-Path $root "profile\settings.toml"
Assert-PlainDirectory $root 'smoke temp root'
Assert-PlainDirectory $fixture 'fixture directory'
Assert-PlainDirectory (Join-Path $fixture "AlphaFolder") 'fixture folder'
Assert-PlainDirectory (Join-Path $fixture "BetaFolder") 'fixture folder'
Assert-PlainFile (Join-Path $fixture "AlphaFolder\note.txt") 'fixture note'
Assert-PlainDirectory (Split-Path $env:CRABBY_SETTINGS_FILE) 'profile directory'
Assert-PlainFile $env:CRABBY_SETTINGS_FILE 'settings file'
New-Item -ItemType Directory -Force (Join-Path $fixture "AlphaFolder") | Out-Null
New-Item -ItemType Directory -Force (Join-Path $fixture "BetaFolder") | Out-Null
"hello" | Set-Content (Join-Path $fixture "AlphaFolder\note.txt")
New-Item -ItemType Directory -Force (Split-Path $env:CRABBY_SETTINGS_FILE) | Out-Null
# Skip first-run migration wizard (modal; would eat synthetic clicks)
"[migration]`nwizard_done = true" | Set-Content $env:CRABBY_SETTINGS_FILE
$env:USERPROFILE = $root
$env:HOME = $root

Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Win32 {
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
}
"@
function Click($hwnd, $x, $y, [switch]$Double) {
  $lp = [IntPtr](($y -shl 16) -bor ($x -band 0xffff))
  [Win32]::PostMessage($hwnd, 0x0201, [IntPtr]1, $lp) | Out-Null  # WM_LBUTTONDOWN
  Start-Sleep -Milliseconds 60
  [Win32]::PostMessage($hwnd, 0x0202, [IntPtr]0, $lp) | Out-Null  # WM_LBUTTONUP
  if ($Double) {
    Start-Sleep -Milliseconds 80
    # Exactly what Windows sends for click 2 with CS_DBLCLKS - the
    # message whose absence caused the 3-click bug on real hardware.
    [Win32]::PostMessage($hwnd, 0x0203, [IntPtr]1, $lp) | Out-Null # WM_LBUTTONDBLCLK
    Start-Sleep -Milliseconds 60
    [Win32]::PostMessage($hwnd, 0x0202, [IntPtr]0, $lp) | Out-Null
  }
}
function Screenshot($name) {
  try {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $path = Join-Path $OutDir $name
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    Log "screenshot $name ($($b.Width)x$($b.Height), $((Get-Item $path).Length) bytes)"
    return $path
  } catch { Log "screenshot $name FAILED: $_"; return $null }
}
function Ram($proc, $label) {
  $proc.Refresh()
  $ws = [math]::Round($proc.WorkingSet64 / 1MB, 1)
  $priv = [math]::Round($proc.PrivateMemorySize64 / 1MB, 1)
  Log "RAM $label working-set=${ws}MB private=${priv}MB cpu=$([math]::Round($proc.TotalProcessorTime.TotalSeconds,2))s"
}

$start = Get-Date
$proc = Start-Process -FilePath (Resolve-Path $Exe) -ArgumentList "`"$fixture`"" -PassThru
Log "launched pid=$($proc.Id) fixture=$fixture"
$title = ""
for ($i = 0; $i -lt 60; $i++) {
  Start-Sleep -Milliseconds 500
  $proc.Refresh()
  if ($proc.HasExited) { break }
  if ($proc.MainWindowTitle) { $title = $proc.MainWindowTitle; break }
}
Check "process-alive" (-not $proc.HasExited) "pid=$($proc.Id)"
Check "window-title" ($title -like "*CrabbyFiles*") "title='$title'"
$hwnd = $proc.MainWindowHandle
Log "hwnd=$hwnd"
[Win32]::SetForegroundWindow($hwnd) | Out-Null
Start-Sleep -Seconds 2
Ram $proc "t~5s"
$shot1 = Screenshot "01-launch.png"

# Wait until t=30s, measure RAM (indexer on tiny fixture profile)
$elapsed = ((Get-Date) - $start).TotalSeconds
if ($elapsed -lt 30) { Start-Sleep -Seconds (30 - $elapsed) }
Ram $proc "t=30s"
Check "alive-30s" (-not $proc.HasExited) ""

# --- Synthetic double-click on first folder row ---
# Layout (logical px @100%): sidebar 232 wide, content top 134
# (tabs 38 + toolbar 58 + header 38), row height 36.
$rect = New-Object Win32+RECT
[Win32]::GetClientRect($hwnd, [ref]$rect) | Out-Null
$cw = $rect.Right - $rect.Left; $ch = $rect.Bottom - $rect.Top
$dpi = [Win32]::GetDpiForWindow($hwnd)
$scale = if ($dpi -gt 0) { $dpi / 96.0 } else { 1.0 }
Log "client size ${cw}x${ch} dpi=$dpi scale=$scale logical-w=$([int]($cw / $scale))"
$opened = $false
foreach ($rowY in @(152, 188)) {
  $x = [int](340 * $scale); $y = [int]($rowY * $scale)
  Log "double-click attempt at client ($x,$y) scale=$scale"
  Click $hwnd $x $y -Double
  Start-Sleep -Seconds 2
  $proc.Refresh(); $title = $proc.MainWindowTitle
  Log "title after double-click: '$title'"
  if ($title -like "AlphaFolder*" -or $title -like "BetaFolder*") { $opened = $true; break }
}
Check "double-click-opens-folder" $opened "title='$title'"
$shot2 = Screenshot "02-after-double-click.png"

# --- Tab "+" click (evidence-only: screenshot diff) ---
# new_tab_rect: tab width = min(200, w-734), + at x=10+tw+4..+40, y 0..38
$tw = [math]::Min(200, $cw / $scale - 734)
$plusX = [int]((10 + $tw + 4 + 20) * $scale); $plusY = [int](19 * $scale)
Log "tab + click at client ($plusX,$plusY)"
Click $hwnd $plusX $plusY
Start-Sleep -Seconds 2
$shot3 = Screenshot "03-after-tab-plus.png"
if ($shot2 -and $shot3) {
  $h2 = (Get-FileHash $shot2).Hash; $h3 = (Get-FileHash $shot3).Hash
  Log "tab-plus screenshot changed: $($h2 -ne $h3) (evidence only, not asserted)"
}

# --- Single instance: second launch must not create a second process ---
$proc2 = Start-Process -FilePath (Resolve-Path $Exe) -ArgumentList "`"$(Join-Path $fixture 'BetaFolder')`"" -PassThru
Start-Sleep -Seconds 4
$count = @(Get-Process crabbyfiles -ErrorAction SilentlyContinue).Count
Check "single-instance" ($count -eq 1) "crabbyfiles processes=$count (second launch pid=$($proc2.Id) exited=$($proc2.HasExited))"
$proc.Refresh(); Log "title after second launch: '$($proc.MainWindowTitle)'"
Screenshot "04-single-instance.png" | Out-Null

# Wait until t=60s for final RAM
$elapsed = ((Get-Date) - $start).TotalSeconds
if ($elapsed -lt 60) { Start-Sleep -Seconds (60 - $elapsed) }
Ram $proc "t=60s"
Check "alive-60s" (-not $proc.HasExited) ""

# Clean shutdown
try { $proc.CloseMainWindow() | Out-Null; Start-Sleep -Seconds 3 } catch {}
if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force; Log "force-killed after CloseMainWindow timeout" }
else { Log "closed cleanly exit=$($proc.ExitCode)" }

if ($failures.Count) { Log "RESULT FAIL: $($failures -join ', ')"; exit 1 }
Log "RESULT PASS"
