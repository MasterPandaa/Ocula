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
$wxsPath = Join-Path $PSScriptRoot "Ocula.wxs"

# Validate XML well-formedness regardless of whether wix.exe is installed locally.
[xml]$null = Get-Content -Raw -Path $wxsPath
Write-Output "Validated WiX XML syntax: $wxsPath"

if (-not $FfmpegX64Dir)   { $FfmpegX64Dir   = Join-Path $repoRoot "vendor\ffmpeg\bin" }
if (-not $FfmpegX86Dir)   { $FfmpegX86Dir   = Join-Path $repoRoot "vendor\ffmpeg-x86\bin" }
if (-not $FfmpegArm64Dir) { $FfmpegArm64Dir = Join-Path $repoRoot "vendor\ffmpeg-arm64\bin" }

$archMap = @{
    "x64"   = @{ Target = "x86_64-pc-windows-msvc";  WixArch = "x64";   ProgFiles = "ProgramFiles64Folder"; FfmpegDir = $FfmpegX64Dir;   DefaultOutDir = Join-Path $repoRoot "target\$Configuration" }
    "x86"   = @{ Target = "i686-pc-windows-msvc";    WixArch = "x86";   ProgFiles = "ProgramFilesFolder";   FfmpegDir = $FfmpegX86Dir;   DefaultOutDir = Join-Path $repoRoot "target\i686-pc-windows-msvc\$Configuration" }
    "arm64" = @{ Target = "aarch64-pc-windows-msvc"; WixArch = "arm64"; ProgFiles = "ProgramFiles64Folder"; FfmpegDir = $FfmpegArm64Dir; DefaultOutDir = Join-Path $repoRoot "target\aarch64-pc-windows-msvc\$Configuration" }
}

$wixCmd = Get-Command wix -ErrorAction SilentlyContinue
if (-not $wixCmd -and -not $DryRun) {
    throw "WiX Toolset v4/v5 ('wix.exe') not found. Install via: dotnet tool install --global wix"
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
    $msiPath = Join-Path $outRoot "Ocula_${Version}_${key}.msi"

    if ($DryRun) {
        Write-Output "[DRY-RUN] wix build `"$wxsPath`" -arch $($spec.WixArch) -d ProductVersion=$Version -d ProgramFilesDir=$($spec.ProgFiles) -d PayloadDir=<staging-$key> -o `"$msiPath`""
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

    $stagingDir = Join-Path $outRoot "staging-msi-$key"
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

    Write-Output "Building $msiPath ..."
    $iconPath = Join-Path $repoRoot "assets\windows\ocula.ico"
    & $wixCmd.Source build $wxsPath `
        -arch $spec.WixArch `
        -d "ProductVersion=$Version" `
        -d "ProgramFilesDir=$($spec.ProgFiles)" `
        -d "PayloadDir=$stagingDir" `
        -d "IconPath=$iconPath" `
        -o $msiPath
    if ($LASTEXITCODE -ne 0) { throw "wix build failed for $key (exit $LASTEXITCODE)." }

    Remove-Item -Recurse -Force $stagingDir
    Write-Output "Built $msiPath ($((Get-Item $msiPath).Length) bytes)"
}
