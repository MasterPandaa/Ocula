param(
    [switch]$SkipCargoBuild,
    [string]$Configuration = "release",
    [switch]$KeepStaging
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$targetDir = Join-Path $repoRoot "target\$Configuration"
$msixRoot = Join-Path $repoRoot "target\msix"
$stagingDir = Join-Path $msixRoot "staging"
$outMsix = Join-Path $msixRoot "Ocula_0.1.0.0_x64.msix"

if (-not $SkipCargoBuild) {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
    $cargoArgs = @("build", "-p", "ocula-shell", "-p", "ocula-wic", "-p", "ocula-mf", "-p", "ocula-ctl")
    if ($Configuration -eq "release") {
        $cargoArgs += "--release"
    }
    Write-Output "Running: cargo $($cargoArgs -join ' ')"
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Cargo build failed with exit code $LASTEXITCODE."
    }
}

$makeAppx = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Recurse -Filter "makeappx.exe" -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match "\\x64\\" } |
    Sort-Object FullName -Descending |
    Select-Object -First 1
if (-not $makeAppx) {
    throw "makeappx.exe (x64) not found under Windows Kits 10."
}

if (Test-Path $stagingDir) {
    Remove-Item -Recurse -Force $stagingDir
}
New-Item -ItemType Directory -Force -Path $stagingDir | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $stagingDir "Assets") | Out-Null

Copy-Item -Path (Join-Path $PSScriptRoot "AppxManifest.xml") -Destination $stagingDir -Force
Copy-Item -Path (Join-Path $PSScriptRoot "Assets\*") -Destination (Join-Path $stagingDir "Assets") -Force

foreach ($artifact in @("ocula_wic.dll", "ocula_shell.dll", "ocula_mf.dll", "ocula-ctl.exe")) {
    $src = Join-Path $targetDir $artifact
    if (-not (Test-Path $src)) {
        throw "Expected artifact missing: $src"
    }
    Copy-Item -Path $src -Destination $stagingDir -Force
}

# Include co-located FFmpeg LGPL runtime DLLs required by ocula_shell.dll and ocula_mf.dll.
$ffmpegBin = Join-Path $repoRoot "vendor\ffmpeg\bin"
if (Test-Path $ffmpegBin) {
    Get-ChildItem -Path $ffmpegBin -Filter "*.dll" |
        Where-Object { $_.Name -match "^(avcodec|avformat|avutil|swscale|swresample)-.*\.dll$" } |
        ForEach-Object { Copy-Item -Path $_.FullName -Destination $stagingDir -Force }
}

if (Test-Path $outMsix) {
    Remove-Item -Force $outMsix
}

Write-Output "Packing MSIX with $($makeAppx.FullName) ..."
& $makeAppx.FullName pack /o /d $stagingDir /p $outMsix
if ($LASTEXITCODE -ne 0) {
    throw "makeappx pack failed with exit code $LASTEXITCODE."
}

if (-not $KeepStaging -and (Test-Path $stagingDir)) {
    Remove-Item -Recurse -Force $stagingDir
}

Write-Output "Built MSIX package: $outMsix ($((Get-Item $outMsix).Length) bytes)"
