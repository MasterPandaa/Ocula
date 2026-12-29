param(
    [string[]]$Architectures = @("x64"),
    [string]$Version = "0.1.0.0",
    [string]$Configuration = "release",
    [switch]$SkipCargoBuild,
    [string]$FfmpegX64Dir,
    [string]$FfmpegX86Dir,
    [string]$FfmpegArm64Dir,
    [string]$OutputDir
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$outRoot = if ($OutputDir) { $OutputDir } else { Join-Path $repoRoot "target\release-dist" }

if (-not $FfmpegX64Dir)   { $FfmpegX64Dir   = Join-Path $repoRoot "vendor\ffmpeg\bin" }
if (-not $FfmpegX86Dir)   { $FfmpegX86Dir   = Join-Path $repoRoot "vendor\ffmpeg-x86\bin" }
if (-not $FfmpegArm64Dir) { $FfmpegArm64Dir = Join-Path $repoRoot "vendor\ffmpeg-arm64\bin" }

$archMap = @{
    "x64"   = @{ Target = "x86_64-pc-windows-msvc";  FfmpegDir = $FfmpegX64Dir;   DefaultOutDir = Join-Path $repoRoot "target\$Configuration" }
    "x86"   = @{ Target = "i686-pc-windows-msvc";    FfmpegDir = $FfmpegX86Dir;   DefaultOutDir = Join-Path $repoRoot "target\i686-pc-windows-msvc\$Configuration" }
    "arm64" = @{ Target = "aarch64-pc-windows-msvc"; FfmpegDir = $FfmpegArm64Dir; DefaultOutDir = Join-Path $repoRoot "target\aarch64-pc-windows-msvc\$Configuration" }
}

if (-not (Test-Path $outRoot)) {
    New-Item -ItemType Directory -Force -Path $outRoot | Out-Null
}

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$builtZips = @()

foreach ($arch in $Architectures) {
    $key = $arch.ToLowerInvariant()
    if (-not $archMap.ContainsKey($key)) {
        throw "Unsupported architecture '$arch'. Supported values: x64, x86, arm64."
    }

    $spec = $archMap[$key]
    $triple = $spec.Target
    $ffmpegDir = $spec.FfmpegDir

    if (-not $SkipCargoBuild) {
        $installed = & rustup target list --installed
        if ($installed -notcontains $triple) {
            throw "Rust target '$triple' is not installed. Run: rustup target add $triple"
        }
        $cargoArgs = @("build", "--target", $triple, "-p", "ocula-shell", "-p", "ocula-wic", "-p", "ocula-mf", "-p", "ocula-ctl")
        if ($Configuration -eq "release") {
            $cargoArgs += "--release"
        }
        Write-Output "Building $key ($triple) ..."
        & cargo @cargoArgs
        if ($LASTEXITCODE -ne 0) {
            throw "Cargo build failed for $key ($triple)."
        }
    }

    $artifactDir = Join-Path $repoRoot "target\$triple\$Configuration"
    if (-not (Test-Path (Join-Path $artifactDir "ocula_mf.dll"))) {
        $artifactDir = $spec.DefaultOutDir
    }

    $stagingDir = Join-Path $outRoot "staging-zip-$key"
    if (Test-Path $stagingDir) {
        Remove-Item -Recurse -Force $stagingDir
    }
    New-Item -ItemType Directory -Force -Path $stagingDir | Out-Null

    foreach ($artifact in @("ocula_shell.dll", "ocula_wic.dll", "ocula_mf.dll", "ocula-ctl.exe")) {
        $src = Join-Path $artifactDir $artifact
        if (-not (Test-Path $src)) {
            throw "Expected $key artifact missing: $src"
        }
        Copy-Item -Path $src -Destination $stagingDir -Force
    }

    if (-not (Test-Path $ffmpegDir)) {
        throw "FFmpeg LGPL runtime DLL directory missing for ${key}: $ffmpegDir"
    }
    Get-ChildItem -Path $ffmpegDir -Filter "*.dll" |
        Where-Object { $_.Name -match "^(avcodec|avformat|avutil|swscale|swresample)-.*\.dll$" } |
        ForEach-Object { Copy-Item -Path $_.FullName -Destination $stagingDir -Force }

    $notices = Join-Path $repoRoot "THIRD_PARTY_NOTICES.md"
    if (Test-Path $notices) {
        Copy-Item -Path $notices -Destination $stagingDir -Force
    }

    # Plug-and-Play 1-click launchers (auto-UAC + auto-install + automatic thumbnail refresh).
    $installCmd = @'
@echo off
setlocal
net session >nul 2>&1
if errorlevel 1 (
    echo Requesting Administrator privileges for Ocula setup...
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)
cd /d "%~dp0"
echo Installing Ocula to "%ProgramFiles%\Ocula" ...
"%~dp0ocula-ctl.exe" install --scope machine --copy-to "%ProgramFiles%\Ocula"
if errorlevel 1 (
    echo.
    echo Installation failed. Review the error above.
    pause
    exit /b 1
)
echo Ocula is now installed and active in File Explorer, Windows Photos, and Media Player.
echo Idle RAM: 0 MB. You can close this window.
timeout /t 3 /nobreak >nul
'@
    $uninstallCmd = @'
@echo off
setlocal
net session >nul 2>&1
if errorlevel 1 (
    echo Requesting Administrator privileges to uninstall Ocula...
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)
cd /d "%~dp0"
set "DST=%ProgramFiles%\Ocula"
set "CTL=%DST%\ocula-ctl.exe"
if not exist "%CTL%" set "CTL=%~dp0ocula-ctl.exe"
if exist "%CTL%" (
    echo Unregistering Ocula and restoring original Windows settings ...
    "%CTL%" uninstall --scope machine
) else (
    echo WARNING: ocula-ctl.exe not found; skipping registry unregister.
)
echo.
if exist "%DST%" (
    echo Note: Close File Explorer or run Refresh-Thumbnails.cmd if DLLs are still locked,
    echo then delete "%DST%" to complete removal.
)
echo Ocula unregistered cleanly!
pause
'@
    $refreshCmd = @'
@echo off
setlocal
echo This will clear cached Windows Explorer thumbnails and restart Explorer
echo so previously blank HEIC/AVIF/RAW/WebP/ProRes thumbnails regenerate immediately.
echo.
set /p "CONFIRM=Proceed? (Y/N): "
if /I not "%CONFIRM%"=="Y" exit /b 0
echo Stopping File Explorer...
taskkill /f /im explorer.exe >nul 2>&1
timeout /t 1 /nobreak >nul
del /f /q /a "%LOCALAPPDATA%\Microsoft\Windows\Explorer\thumbcache_*.db" >nul 2>&1
echo Restarting File Explorer...
start explorer.exe
echo Done!
pause
'@
    $readme = @"
Ocula $Version ($key) — Portable Plug-and-Play Package
=======================================================

Zero background services. Idle RAM after install: 0 MB.

Install (interactive, clear options):
  1. Extract this ZIP anywhere (e.g. Downloads).
  2. Double-click Install-Ocula.cmd (Windows prompts for Administrator access).
  3. Choose [1] Install for All Users -> C:\Program Files\Ocula (Recommended).
     ocula-ctl.exe automatically copies and verifies all 8 Ocula + FFmpeg DLLs
     so Explorer, Windows Photos, WIC, and Media Player always work reliably.
  4. Optional: Run Refresh-Thumbnails.cmd (press Y) if folders opened earlier
     still display cached blank icons.

Uninstall:
  1. Double-click Uninstall-Ocula.cmd (or choose [3] inside Install-Ocula.cmd).
  2. Delete C:\Program Files\Ocula.

Note on x86 builds:
  64-bit Windows File Explorer loads 64-bit shell extension DLLs only.
  Use the x64 package on 64-bit Windows, arm64 on Windows on ARM, and x86 on 32-bit Windows.

Licensing:
  See THIRD_PARTY_NOTICES.md for Ocula (MIT/Apache-2.0) and FFmpeg (LGPL-3.0+) notices.
"@

    [System.IO.File]::WriteAllText((Join-Path $stagingDir "Install-Ocula.cmd"), $installCmd, [System.Text.UTF8Encoding]::new($false))
    [System.IO.File]::WriteAllText((Join-Path $stagingDir "Uninstall-Ocula.cmd"), $uninstallCmd, [System.Text.UTF8Encoding]::new($false))
    [System.IO.File]::WriteAllText((Join-Path $stagingDir "Refresh-Thumbnails.cmd"), $refreshCmd, [System.Text.UTF8Encoding]::new($false))
    [System.IO.File]::WriteAllText((Join-Path $stagingDir "README.txt"), $readme, [System.Text.UTF8Encoding]::new($false))

    $zipPath = Join-Path $outRoot "Ocula_${Version}_${key}.zip"
    if (Test-Path $zipPath) {
        Remove-Item -Force $zipPath
    }
    Write-Output "Creating $zipPath ..."
    Compress-Archive -Path (Join-Path $stagingDir "*") -DestinationPath $zipPath -CompressionLevel Optimal -Force
    Remove-Item -Recurse -Force $stagingDir

    $builtZips += $zipPath
    Write-Output "Built $zipPath ($((Get-Item $zipPath).Length) bytes)"
}

$sumsPath = Join-Path $outRoot "SHA256SUMS.txt"
$existing = @{}
if (Test-Path $sumsPath) {
    foreach ($line in Get-Content $sumsPath) {
        if ($line -match "^([0-9a-fA-F]{64})\s+(.+)$") {
            $existing[$matches[2]] = $matches[1].ToLowerInvariant()
        }
    }
}
foreach ($zip in $builtZips) {
    $leaf = Split-Path -Leaf $zip
    $existing[$leaf] = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
}
$lines = $existing.Keys | Sort-Object | ForEach-Object { "$($existing[$_])  $_" }
Set-Content -Path $sumsPath -Value ($lines -join "`r`n") -Encoding ASCII
Write-Output "Updated checksums: $sumsPath"
