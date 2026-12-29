param(
    [string]$MsixPath,
    [string]$CertPath,
    [string]$PackageName = "Ocula.ImageAndShellExtensions",
    [string]$CacheDir,
    [switch]$Force,
    [switch]$ConfirmExplorerRestart,
    [switch]$SkipExplorerRestart,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $MsixPath) {
    $MsixPath = Join-Path $repoRoot "target\release-msix\Ocula_0.1.0.0_x64.msix"
}
if (-not (Test-Path $MsixPath)) {
    throw "MSIX package not found: $MsixPath"
}

$refreshScript = Join-Path $PSScriptRoot "refresh-thumbnail-cache.ps1"
if (-not (Test-Path $refreshScript)) {
    throw "Missing helper script: $refreshScript"
}

if ($DryRun) {
    Write-Output "[DRY-RUN] Clean install plan for $MsixPath (package=$PackageName)"
    Write-Output "[DRY-RUN] 1. Check and remove any existing '$PackageName' AppxPackage."
    if ($CertPath) {
        Write-Output "[DRY-RUN] 2. Import dev certificate '$CertPath' into Cert:\LocalMachine\TrustedPeople."
    } else {
        Write-Output "[DRY-RUN] 2. Verify production Authenticode signature via Get-AuthenticodeSignature."
    }
    Write-Output "[DRY-RUN] 3. Install via Add-AppxPackage -Path '$MsixPath' -ForceApplicationShutdown."
    Write-Output "[DRY-RUN] 4. Verify registration via Get-AppxPackage -Name '$PackageName'."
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
    Write-Output "Removing existing package $($existing.PackageFullName) ..."
    Remove-AppxPackage -Package $existing.PackageFullName
}

if ($CertPath) {
    $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator
    )
    if (-not $isAdmin) {
        throw "Elevated PowerShell is required to import '$CertPath' into LocalMachine\TrustedPeople."
    }
    if (-not (Test-Path $CertPath)) {
        throw "Certificate not found: $CertPath"
    }
    Write-Output "Trusting certificate $CertPath ..."
    Import-Certificate -FilePath $CertPath -CertStoreLocation "Cert:\LocalMachine\TrustedPeople" | Out-Null
} else {
    $sig = Get-AuthenticodeSignature -FilePath $MsixPath
    if ($sig.Status -ne "Valid") {
        throw "MSIX signature is not valid (status=$($sig.Status)). Provide -CertPath for dev sideload or sign with sign-release.ps1."
    }
}

Write-Output "Installing $MsixPath ..."
Add-AppxPackage -Path $MsixPath -ForceApplicationShutdown

$installed = Get-AppxPackage -Name $PackageName -ErrorAction SilentlyContinue
if (-not $installed) {
    throw "Package verification failed: '$PackageName' not found after Add-AppxPackage."
}
Write-Output "Installed $($installed.PackageFullName) cleanly."

$refreshParams = @{}
if ($CacheDir) { $refreshParams["CacheDir"] = $CacheDir }
if ($Force) { $refreshParams["Force"] = $true }
if ($ConfirmExplorerRestart) { $refreshParams["ConfirmExplorerRestart"] = $true }
if ($SkipExplorerRestart) { $refreshParams["SkipExplorerRestart"] = $true }
& $refreshScript @refreshParams
