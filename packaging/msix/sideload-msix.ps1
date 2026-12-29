param(
    [string]$MsixPath,
    [string]$CertPath,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$msixRoot = Join-Path $repoRoot "target\msix"
if (-not $MsixPath) {
    $MsixPath = Join-Path $msixRoot "Ocula_0.1.0.0_x64.msix"
}
if (-not $CertPath) {
    $CertPath = Join-Path $msixRoot "OculaDev.cer"
}

if ($Uninstall) {
    $pkg = Get-AppxPackage -Name "Ocula.ImageAndShellExtensions" -ErrorAction SilentlyContinue
    if (-not $pkg) {
        Write-Output "Ocula package is not currently installed."
        exit 0
    }
    Remove-AppxPackage -Package $pkg.PackageFullName
    Write-Output "Removed $($pkg.PackageFullName)."
    exit 0
}

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator
)
if (-not $isAdmin) {
    throw "Run this script from an elevated PowerShell prompt to trust the self-signed dev certificate."
}
if (-not (Test-Path $CertPath)) {
    throw "Certificate not found at $CertPath. Run sign-msix.ps1 first."
}
if (-not (Test-Path $MsixPath)) {
    throw "MSIX package not found at $MsixPath. Run build-msix.ps1 and sign-msix.ps1 first."
}

Write-Output "Trusting $CertPath in LocalMachine\TrustedPeople ..."
Import-Certificate -FilePath $CertPath -CertStoreLocation "Cert:\LocalMachine\TrustedPeople" | Out-Null

Write-Output "Sideloading $MsixPath ..."
Add-AppxPackage -Path $MsixPath -ForceApplicationShutdown
Write-Output "Installed Ocula MSIX package successfully."
