param(
    [string[]]$Architectures = @("x64"),
    [string]$Version = "0.1.0.0",
    [string]$Configuration = "release",
    [switch]$SkipCargoBuild,
    [switch]$DryRun,
    [string]$FfmpegX64Dir,
    [string]$FfmpegX86Dir,
    [string]$FfmpegArm64Dir,
    [string]$OutputDir
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$outRoot = if ($OutputDir) { $OutputDir } else { Join-Path $repoRoot "target\release-dist" }
$issPath = Join-Path $PSScriptRoot "Ocula.iss"

if (-not $FfmpegX64Dir)   { $FfmpegX64Dir   = Join-Path $repoRoot "vendor\ffmpeg\bin" }
if (-not $FfmpegX86Dir)   { $FfmpegX86Dir   = Join-Path $repoRoot "vendor\ffmpeg-x86\bin" }
if (-not $FfmpegArm64Dir) { $FfmpegArm64Dir = Join-Path $repoRoot "vendor\ffmpeg-arm64\bin" }

$archMap = @{
    "x64"   = @{ Target = "x86_64-pc-windows-msvc";  FfmpegDir = $FfmpegX64Dir;   DefaultOutDir = Join-Path $repoRoot "target\$Configuration" }
    "x86"   = @{ Target = "i686-pc-windows-msvc";    FfmpegDir = $FfmpegX86Dir;   DefaultOutDir = Join-Path $repoRoot "target\i686-pc-windows-msvc\$Configuration" }
    "arm64" = @{ Target = "aarch64-pc-windows-msvc"; FfmpegDir = $FfmpegArm64Dir; DefaultOutDir = Join-Path $repoRoot "target\aarch64-pc-windows-msvc\$Configuration" }
}

$iscc = Get-Command iscc -ErrorAction SilentlyContinue
$isccPath = if ($iscc) {
    $iscc.Source
} elseif (Test-Path "C:\Program Files (x86)\Inno Setup 6\ISCC.exe") {
    "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
} elseif (Test-Path "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") {
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
} else {
    $null
}

if (-not $isccPath -and -not $DryRun) {
    throw "Inno Setup 6 ('ISCC.exe') not found. Install via: winget install JRSoftware.InnoSetup"
}

if (-not (Test-Path $outRoot)) {
    New-Item -ItemType Directory -Force -Path $outRoot | Out-Null
}

foreach ($arch in $Architectures) {
    $key = $arch.ToLowerInvariant()
    if (-not $archMap.ContainsKey($key)) {
        throw "Unsupported architecture '$arch'. Supported values: x64, x86, arm64."
    }
    $spec = $archMap[$key]
    $exePath = Join-Path $outRoot "Ocula-Setup-${Version}-${key}.exe"

    if ($DryRun) {
        Write-Output "[DRY-RUN] ISCC.exe /DAppVersion=$Version /DAppArch=$key /DPayloadDir=<staging-$key> /DOutputDir=`"$outRoot`" `"$issPath`" -> `"$exePath`""
        continue
    }

    $triple = $spec.Target
    if (-not $SkipCargoBuild) {
        $cargoArgs = @("build", "--target", $triple, "-p", "ocula-shell", "-p", "ocula-wic", "-p", "ocula-mf", "-p", "ocula-ctl")
        if ($Configuration -eq "release") { $cargoArgs += "--release" }
        & cargo @cargoArgs
        if ($LASTEXITCODE -ne 0) { throw "Cargo build failed for $key ($triple)." }
    }

    $artifactDir = Join-Path $repoRoot "target\$triple\$Configuration"
    if (-not (Test-Path (Join-Path $artifactDir "ocula_mf.dll"))) {
        $artifactDir = $spec.DefaultOutDir
    }

    $stagingDir = Join-Path $outRoot "staging-exe-$key"
    if (Test-Path $stagingDir) { Remove-Item -Recurse -Force $stagingDir }
    New-Item -ItemType Directory -Force -Path $stagingDir | Out-Null

    foreach ($artifact in @("ocula_shell.dll", "ocula_wic.dll", "ocula_mf.dll", "ocula-ctl.exe")) {
        $src = Join-Path $artifactDir $artifact
        if (-not (Test-Path $src)) { throw "Expected $key artifact missing: $src" }
        Copy-Item -Path $src -Destination $stagingDir -Force
    }
    Get-ChildItem -Path $spec.FfmpegDir -Filter "*.dll" |
        Where-Object { $_.Name -match "^(avcodec|avformat|avutil|swscale|swresample)-.*\.dll$" } |
        ForEach-Object { Copy-Item -Path $_.FullName -Destination $stagingDir -Force }
    Copy-Item -Path (Join-Path $repoRoot "THIRD_PARTY_NOTICES.md") -Destination $stagingDir -Force

    Write-Output "Building $exePath ..."
    & $isccPath "/DAppVersion=$Version" "/DAppArch=$key" "/DPayloadDir=$stagingDir" "/DOutputDir=$outRoot" $issPath
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed for $key (exit $LASTEXITCODE)." }

    Remove-Item -Recurse -Force $stagingDir
    Write-Output "Built $exePath ($((Get-Item $exePath).Length) bytes)"
}
