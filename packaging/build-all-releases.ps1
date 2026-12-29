param(
    [string[]]$Architectures = @("x64", "x86", "arm64"),
    [string[]]$Formats = @("zip", "msix", "msi", "exe"),
    [string]$Version = "0.1.0.0",
    [string]$Configuration = "release",
    [switch]$SkipCargoBuild,
    [switch]$DryRun,
    [string]$OutputDir
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$outRoot = if ($OutputDir) { $OutputDir } else { Join-Path $repoRoot "target\release-dist" }
if (-not (Test-Path $outRoot)) {
    New-Item -ItemType Directory -Force -Path $outRoot | Out-Null
}

foreach ($fmt in $Formats) {
    $key = $fmt.ToLowerInvariant()
    switch ($key) {
        "zip" {
            if ($DryRun) {
                Write-Output "[DRY-RUN] packaging\zip\build-zip.ps1 -Architectures @($($Architectures -join ',')) -Version $Version -OutputDir `"$outRoot`""
            } else {
                & (Join-Path $PSScriptRoot "zip\build-zip.ps1") `
                    -Architectures $Architectures `
                    -Version $Version `
                    -Configuration $Configuration `
                    -SkipCargoBuild:$SkipCargoBuild `
                    -OutputDir $outRoot
            }
        }
        "msix" {
            if ($DryRun) {
                Write-Output "[DRY-RUN] packaging\msix\build-release.ps1 -Architectures @($($Architectures -join ',')) -Version $Version"
            } else {
                & (Join-Path $PSScriptRoot "msix\build-release.ps1") `
                    -Architectures $Architectures `
                    -Version $Version `
                    -Configuration $Configuration `
                    -SkipCargoBuild:$SkipCargoBuild
            }
        }
        "msi" {
            & (Join-Path $PSScriptRoot "msi\build-msi.ps1") `
                -Architectures $Architectures `
                -Version $Version `
                -Configuration $Configuration `
                -SkipCargoBuild:$SkipCargoBuild `
                -DryRun:$DryRun `
                -OutputDir $outRoot
        }
        "exe" {
            & (Join-Path $PSScriptRoot "exe\build-exe.ps1") `
                -Architectures $Architectures `
                -Version $Version `
                -Configuration $Configuration `
                -SkipCargoBuild:$SkipCargoBuild `
                -DryRun:$DryRun `
                -OutputDir $outRoot
        }
        default {
            throw "Unsupported package format '$fmt'. Supported values: zip, msix, msi, exe."
        }
    }
}

if (-not $DryRun) {
    $artifacts = Get-ChildItem -Path $outRoot -File |
        Where-Object { $_.Extension -in @(".zip", ".msi", ".exe", ".msix", ".msixbundle") } |
        Sort-Object Name
    if ($artifacts.Count -gt 0) {
        $sumsPath = Join-Path $outRoot "SHA256SUMS.txt"
        $lines = foreach ($item in $artifacts) {
            $hash = (Get-FileHash -Algorithm SHA256 -Path $item.FullName).Hash.ToLowerInvariant()
            "$hash  $($item.Name)"
        }
        Set-Content -Path $sumsPath -Value ($lines -join "`r`n") -Encoding ASCII
        Write-Output "Wrote unified checksums: $sumsPath ($($artifacts.Count) artifacts)"
    }
}
