param(
    [string]$PackageName = "Ocula.ImageAndShellExtensions",
    [string]$DevCertSubject = "CN=OculaDev",
    [switch]$RemoveDevCert,
    [string]$CacheDir,
    [switch]$Force,
    [switch]$ConfirmExplorerRestart,
    [switch]$SkipExplorerRestart,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

$refreshScript = Join-Path $PSScriptRoot "refresh-thumbnail-cache.ps1"
if (-not (Test-Path $refreshScript)) {
    throw "Missing helper script: $refreshScript"
}

if ($DryRun) {
    Write-Output "[DRY-RUN] Clean uninstall plan for package '$PackageName'"
    Write-Output "[DRY-RUN] 1. Query and remove '$PackageName' via Remove-AppxPackage."
    Write-Output "[DRY-RUN] 2. Assert zero remaining Get-AppxPackage entries for '$PackageName'."
    if ($RemoveDevCert) {
        Write-Output "[DRY-RUN] 3. Remove matching '$DevCertSubject' cert(s) from Cert:\LocalMachine\TrustedPeople."
    }
    $cacheParams = @{ DryRun = $true }
    if ($CacheDir) { $cacheParams["CacheDir"] = $CacheDir }
    if ($Force) { $cacheParams["Force"] = $true }
    if ($ConfirmExplorerRestart) { $cacheParams["ConfirmExplorerRestart"] = $true }
    if ($SkipExplorerRestart) { $cacheParams["SkipExplorerRestart"] = $true }
    & $refreshScript @cacheParams
    exit 0
}

$existing = Get-AppxPackage -Name $PackageName -ErrorAction SilentlyContinue
if ($existing) {
    Write-Output "Removing $($existing.PackageFullName) ..."
    Remove-AppxPackage -Package $existing.PackageFullName
} else {
    Write-Output "Package '$PackageName' is not currently installed."
}

$remaining = Get-AppxPackage -Name $PackageName -ErrorAction SilentlyContinue
if ($remaining) {
    throw "Uninstall incomplete: $($remaining.PackageFullName) is still registered."
}

if ($RemoveDevCert) {
    $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator
    )
    if (-not $isAdmin) {
        throw "Elevated PowerShell is required to remove certificates from LocalMachine\TrustedPeople."
    }
    Get-ChildItem "Cert:\LocalMachine\TrustedPeople" -ErrorAction SilentlyContinue |
        Where-Object { $_.Subject -eq $DevCertSubject } |
        ForEach-Object {
            Write-Output "Removing certificate $($_.Thumbprint) ($($_.Subject)) ..."
            Remove-Item -Path $_.PSPath -Force
        }
}

$refreshParams = @{}
if ($CacheDir) { $refreshParams["CacheDir"] = $CacheDir }
if ($Force) { $refreshParams["Force"] = $true }
if ($ConfirmExplorerRestart) { $refreshParams["ConfirmExplorerRestart"] = $true }
if ($SkipExplorerRestart) { $refreshParams["SkipExplorerRestart"] = $true }
& $refreshScript @refreshParams

Write-Output "Clean uninstall complete for '$PackageName'."
