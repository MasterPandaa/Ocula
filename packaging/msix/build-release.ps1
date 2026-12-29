param(
    [string[]]$Architectures = @("x64"),
    [string]$Version = "0.1.0.0",
    [string]$Configuration = "release",
    [switch]$SkipCargoBuild,
    [switch]$CreateBundle,
    [switch]$KeepStaging,
    [string]$FfmpegX64Dir,
    [string]$FfmpegX86Dir,
    [string]$FfmpegArm64Dir
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$outRoot = Join-Path $repoRoot "target\release-msix"
$manifestTemplate = Join-Path $PSScriptRoot "AppxManifest.xml"
$assetsDir = Join-Path $PSScriptRoot "Assets"

if (-not $FfmpegX64Dir) {
    $FfmpegX64Dir = Join-Path $repoRoot "vendor\ffmpeg\bin"
}
if (-not $FfmpegX86Dir) {
    $FfmpegX86Dir = Join-Path $repoRoot "vendor\ffmpeg-x86\bin"
}
if (-not $FfmpegArm64Dir) {
    $FfmpegArm64Dir = Join-Path $repoRoot "vendor\ffmpeg-arm64\bin"
}

$archMap = @{
    "x64" = @{
        Target = "x86_64-pc-windows-msvc"
        FfmpegDir = $FfmpegX64Dir
        DefaultOutDir = Join-Path $repoRoot "target\$Configuration"
    }
    "x86" = @{
        Target = "i686-pc-windows-msvc"
        FfmpegDir = $FfmpegX86Dir
        DefaultOutDir = Join-Path $repoRoot "target\i686-pc-windows-msvc\$Configuration"
    }
    "arm64" = @{
        Target = "aarch64-pc-windows-msvc"
        FfmpegDir = $FfmpegArm64Dir
        DefaultOutDir = Join-Path $repoRoot "target\aarch64-pc-windows-msvc\$Configuration"
    }
}

$makeAppx = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Recurse -Filter "makeappx.exe" -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match "\\x64\\" } |
    Sort-Object FullName -Descending |
    Select-Object -First 1
if (-not $makeAppx) {
    throw "makeappx.exe (x64) not found under Windows Kits 10."
}

if (-not (Test-Path $outRoot)) {
    New-Item -ItemType Directory -Force -Path $outRoot | Out-Null
}

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$installedTargets = @()
if (-not $SkipCargoBuild) {
    $installedTargets = & rustup target list --installed
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to query installed rustup targets."
    }
}

$builtPackages = @()

foreach ($arch in $Architectures) {
    $key = $arch.ToLowerInvariant()
    if (-not $archMap.ContainsKey($key)) {
        throw "Unsupported architecture '$arch'. Supported values: x64, x86, arm64."
    }

    $spec = $archMap[$key]
    $triple = $spec.Target
    $ffmpegDir = $spec.FfmpegDir

    if (-not $SkipCargoBuild) {
        if ($installedTargets -notcontains $triple) {
            throw "Rust target '$triple' is not installed. Run: rustup target add $triple"
        }
        $cargoArgs = @(
            "build",
            "--target", $triple,
            "-p", "ocula-shell",
            "-p", "ocula-wic",
            "-p", "ocula-mf",
            "-p", "ocula-ctl"
        )
        if ($Configuration -eq "release") {
            $cargoArgs += "--release"
        }
        Write-Output "Building $key ($triple): cargo $($cargoArgs -join ' ')"
        & cargo @cargoArgs
        if ($LASTEXITCODE -ne 0) {
            throw "Cargo build failed for $key ($triple) with exit code $LASTEXITCODE."
        }
    }

    $artifactDir = Join-Path $repoRoot "target\$triple\$Configuration"
    if (-not (Test-Path (Join-Path $artifactDir "ocula_mf.dll"))) {
        $artifactDir = $spec.DefaultOutDir
    }

    $stagingDir = Join-Path $outRoot "staging-$key"
    if (Test-Path $stagingDir) {
        Remove-Item -Recurse -Force $stagingDir
    }
    New-Item -ItemType Directory -Force -Path $stagingDir | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $stagingDir "Assets") | Out-Null

    # Stage AppxManifest.xml with requested ProcessorArchitecture and Version without mutating source.
    $manifestXml = Get-Content -Raw -Path $manifestTemplate
    $manifestXml = [regex]::Replace($manifestXml, 'ProcessorArchitecture="[^"]+"', "ProcessorArchitecture=`"$key`"")
    $manifestXml = [regex]::Replace($manifestXml, '(<Identity[^>]*\sVersion=")[^"]+(")', "`${1}$Version`${2}")
    [System.IO.File]::WriteAllText((Join-Path $stagingDir "AppxManifest.xml"), $manifestXml, [System.Text.UTF8Encoding]::new($false))

    Copy-Item -Path (Join-Path $assetsDir "*") -Destination (Join-Path $stagingDir "Assets") -Force

    foreach ($artifact in @("ocula_shell.dll", "ocula_wic.dll", "ocula_mf.dll", "ocula-ctl.exe")) {
        $src = Join-Path $artifactDir $artifact
        if (-not (Test-Path $src)) {
            throw "Expected $key artifact missing: $src"
        }
        Copy-Item -Path $src -Destination $stagingDir -Force
    }

    if (Test-Path $ffmpegDir) {
        Get-ChildItem -Path $ffmpegDir -Filter "*.dll" |
            Where-Object { $_.Name -match "^(avcodec|avformat|avutil|swscale|swresample)-.*\.dll$" } |
            ForEach-Object { Copy-Item -Path $_.FullName -Destination $stagingDir -Force }
    } else {
        throw "FFmpeg LGPL runtime DLL directory missing for ${key}: $ffmpegDir"
    }

    $msixPath = Join-Path $outRoot "Ocula_${Version}_${key}.msix"
    if (Test-Path $msixPath) {
        Remove-Item -Force $msixPath
    }

    Write-Output "Packing $msixPath ..."
    & $makeAppx.FullName pack /o /d $stagingDir /p $msixPath
    if ($LASTEXITCODE -ne 0) {
        throw "makeappx pack failed for $key with exit code $LASTEXITCODE."
    }

    if (-not $KeepStaging -and (Test-Path $stagingDir)) {
        Remove-Item -Recurse -Force $stagingDir
    }

    $builtPackages += $msixPath
    Write-Output "Built $msixPath ($((Get-Item $msixPath).Length) bytes)"
}

if ($CreateBundle -and $builtPackages.Count -ge 2) {
    $bundleDir = Join-Path $outRoot "bundle-staging"
    if (Test-Path $bundleDir) {
        Remove-Item -Recurse -Force $bundleDir
    }
    New-Item -ItemType Directory -Force -Path $bundleDir | Out-Null
    foreach ($pkg in $builtPackages) {
        Copy-Item -Path $pkg -Destination $bundleDir -Force
    }
    $bundlePath = Join-Path $outRoot "Ocula_${Version}_x64_arm64.msixbundle"
    if (Test-Path $bundlePath) {
        Remove-Item -Force $bundlePath
    }
    Write-Output "Creating MSIX bundle: $bundlePath ..."
    & $makeAppx.FullName bundle /o /d $bundleDir /p $bundlePath
    if ($LASTEXITCODE -ne 0) {
        throw "makeappx bundle failed with exit code $LASTEXITCODE."
    }
    if (-not $KeepStaging -and (Test-Path $bundleDir)) {
        Remove-Item -Recurse -Force $bundleDir
    }
    $builtPackages += $bundlePath
    Write-Output "Built bundle: $bundlePath ($((Get-Item $bundlePath).Length) bytes)"
}

$sumsPath = Join-Path $outRoot "SHA256SUMS.txt"
$sumLines = foreach ($pkg in $builtPackages) {
    $hash = (Get-FileHash -Algorithm SHA256 -Path $pkg).Hash.ToLowerInvariant()
    "$hash  $(Split-Path -Leaf $pkg)"
}
Set-Content -Path $sumsPath -Value ($sumLines -join "`r`n") -Encoding ASCII
Write-Output "Wrote checksums: $sumsPath"
