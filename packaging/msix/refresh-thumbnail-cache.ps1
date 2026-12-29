param(
    [string]$CacheDir,
    [switch]$Force,
    [switch]$ConfirmExplorerRestart,
    [switch]$SkipExplorerRestart,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

$realExplorerCache = [System.IO.Path]::GetFullPath(
    (Join-Path $env:LOCALAPPDATA "Microsoft\Windows\Explorer")
).TrimEnd('\')

if (-not $CacheDir) {
    $CacheDir = $realExplorerCache
}

$trimmed = $CacheDir.Trim()
if (-not $trimmed -or $trimmed -match '^[A-Za-z]:\\?$') {
    throw "Refusing to clear unsafe CacheDir: '$CacheDir'."
}

$resolvedCacheDir = [System.IO.Path]::GetFullPath($trimmed).TrimEnd('\')
$isRealExplorerCache = $resolvedCacheDir.Equals($realExplorerCache, [System.StringComparison]::OrdinalIgnoreCase)

if (-not (Test-Path $resolvedCacheDir)) {
    Write-Output "Thumbnail cache directory does not exist (nothing to clean): $resolvedCacheDir"
    exit 0
}

$targets = @(Get-ChildItem -Path $resolvedCacheDir -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -like "thumbcache_*.db" -or $_.Name -like "iconcache_*.db" })

Write-Output "Found $($targets.Count) cache database file(s) in $resolvedCacheDir"

if ($DryRun) {
    foreach ($t in $targets) {
        Write-Output "[DRY-RUN] Would remove $($t.FullName)"
    }
    if ($isRealExplorerCache -and -not $Force) {
        Write-Output "[DRY-RUN] Note: -Force is required when deleting from the real Explorer cache."
    }
    if ($SkipExplorerRestart) {
        Write-Output "[DRY-RUN] Would notify SHChangeNotify(SHCNE_ASSOCCHANGED) without restarting explorer.exe."
    } elseif ($ConfirmExplorerRestart) {
        Write-Output "[DRY-RUN] Would restart explorer.exe and notify SHChangeNotify(SHCNE_ASSOCCHANGED)."
    } else {
        Write-Output "[DRY-RUN] Would prompt for confirmation (or skip in non-interactive mode) before restarting explorer.exe."
    }
    exit 0
}

if ($isRealExplorerCache -and -not $Force) {
    throw "Refusing to delete $($targets.Count) cache database file(s) from the real Explorer cache ('$resolvedCacheDir') without -Force."
}

$shouldRestartExplorer = $false
if (-not $SkipExplorerRestart) {
    if ($ConfirmExplorerRestart) {
        $shouldRestartExplorer = $true
    } elseif ([Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
        $reply = Read-Host "About to remove $($targets.Count) cache file(s) in '$resolvedCacheDir'. Type YES to stop and restart explorer.exe"
        if ($reply -eq "YES") {
            $shouldRestartExplorer = $true
        } else {
            Write-Output "Skipping explorer.exe restart (confirmation declined)."
        }
    } else {
        Write-Warning "Skipping explorer.exe restart in non-interactive mode; pass -ConfirmExplorerRestart (or -SkipExplorerRestart) to make behavior explicit."
    }
}

$restartedExplorer = $false
if ($shouldRestartExplorer) {
    Write-Output "Stopping explorer.exe to release thumbnail cache locks ..."
    Stop-Process -Name explorer -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 600
    $restartedExplorer = $true
}

$removed = 0
foreach ($t in $targets) {
    try {
        Remove-Item -Path $t.FullName -Force -ErrorAction Stop
        $removed++
    } catch {
        Write-Warning "Could not remove locked cache file $($t.FullName): $($_.Exception.Message)"
    }
}

if ($restartedExplorer) {
    Write-Output "Restarting explorer.exe ..."
    Start-Process explorer.exe | Out-Null
}

# Notify Windows Shell that file associations / thumbnail handlers changed.
if (-not ("OculaShellNotify" -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class OculaShellNotify {
    [DllImport("shell32.dll")]
    public static extern void SHChangeNotify(int wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);
}
"@
}
[OculaShellNotify]::SHChangeNotify(0x08000000, 0x0000, [IntPtr]::Zero, [IntPtr]::Zero)

if ($restartedExplorer) {
    $ie4 = Join-Path $env:SystemRoot "System32\ie4uinit.exe"
    if (Test-Path $ie4) {
        & $ie4 -show | Out-Null
    }
}

Write-Output "Thumbnail cache refresh complete (removed=$removed, total=$($targets.Count), restarted_explorer=$restartedExplorer)."
